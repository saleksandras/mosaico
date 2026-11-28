#include "wifi_picker.h"

#include <stdlib.h>
#include <string.h>
#include "bsp/esp_mosaico.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "wifi_station.h"

static lv_obj_t *picker;
static lv_obj_t *settings_screen;
static lv_obj_t *rescan;
static lv_obj_t *status;
static lv_obj_t *list;
static lv_obj_t *password;
static lv_obj_t *keyboard;
static lv_obj_t *connect_button;

static wifi_ap_record_t *networks;
static const wifi_ap_record_t *selected;
static bool busy;

typedef enum { NO_PASSWORD, PERSONAL_PASSWORD, UNSUPPORTED } network_access_t;

static network_access_t network_access(wifi_auth_mode_t auth)
{
    switch (auth) {
    case WIFI_AUTH_OPEN:
    case WIFI_AUTH_OWE:
        return NO_PASSWORD;
    case WIFI_AUTH_WPA_PSK:
    case WIFI_AUTH_WPA2_PSK:
    case WIFI_AUTH_WPA_WPA2_PSK:
    case WIFI_AUTH_WPA3_PSK:
    case WIFI_AUTH_WPA2_WPA3_PSK:
        return PERSONAL_PASSWORD;
    default:
        return UNSUPPORTED;
    }
}

static lv_obj_t *button(lv_obj_t *parent, const char *text, lv_event_cb_t on_click)
{
    lv_obj_t *obj = lv_button_create(parent);
    lv_obj_set_height(obj, 48);
    lv_obj_t *label = lv_label_create(obj);
    lv_label_set_text(label, text);
    lv_obj_center(label);
    lv_obj_add_event_cb(obj, on_click, LV_EVENT_CLICKED, NULL);
    return obj;
}

static void set_busy(bool value)
{
    busy = value;
    lv_obj_set_state(rescan, LV_STATE_DISABLED, value);
    lv_obj_set_flag(list, LV_OBJ_FLAG_HIDDEN, value);
}

static void show_password_form(bool visible)
{
    lv_obj_set_flag(password, LV_OBJ_FLAG_HIDDEN, !visible);
    lv_obj_set_flag(keyboard, LV_OBJ_FLAG_HIDDEN, !visible);
    lv_obj_set_flag(connect_button, LV_OBJ_FLAG_HIDDEN, !visible);
    lv_obj_set_flag(list, LV_OBJ_FLAG_HIDDEN, visible || busy);
    lv_obj_set_flag(rescan, LV_OBJ_FLAG_HIDDEN, visible);
    lv_textarea_set_text(password, "");
    if (!visible) selected = NULL;
}

static void back(lv_event_t *event)
{
    if (!lv_obj_has_flag(password, LV_OBJ_FLAG_HIDDEN)) {
        show_password_form(false);
        lv_label_set_text(status, "Choose a network");
    } else {
        lv_screen_load(settings_screen);
    }
}

static void join_worker(void *arg)
{
    wifi_config_t *config = arg;
    bool saved;
    esp_err_t err = wifi_station_join(config, &saved);
    char ssid[33] = {0};
    memcpy(ssid, config->sta.ssid, sizeof(config->sta.ssid));
    memset(config, 0, sizeof(*config));
    free(config);

    if (bsp_display_lock(-1)) {
        set_busy(false);
        if (err == ESP_OK) {
            lv_label_set_text_fmt(status, saved ? "Connected to %s" : "Connected to %s. Could not save network.", ssid);
        } else if (err == ESP_ERR_TIMEOUT) {
            lv_label_set_text(status, "Connection timed out. Choose a network to retry.");
        } else {
            lv_label_set_text(status, "Could not connect. Choose a network to retry.");
        }
        bsp_display_unlock();
    }
    vTaskDelete(NULL);
}

static void connect_selected(lv_event_t *event)
{
    if (busy || !selected) return;
    const char *text = lv_textarea_get_text(password);
    size_t length = strlen(text);
    if (network_access(selected->authmode) == PERSONAL_PASSWORD && length == 0) {
        lv_label_set_text(status, "Enter the network password");
        return;
    }
    wifi_config_t *config = calloc(1, sizeof(*config));
    if (!config) {
        lv_label_set_text(status, "Insufficient memory. Please retry.");
        return;
    }
    if (length > sizeof(config->sta.password)) {
        free(config);
        lv_label_set_text(status, "Password exceeds 64 bytes");
        return;
    }
    memcpy(config->sta.ssid, selected->ssid, sizeof(config->sta.ssid));
    memcpy(config->sta.password, text, length);
    config->sta.threshold.authmode = selected->authmode;
    if (xTaskCreate(join_worker, "wifi_join", 6144, config, 4, NULL) != pdPASS) {
        memset(config, 0, sizeof(*config));
        free(config);
        lv_label_set_text(status, "Could not start connection. Please retry.");
        return;
    }
    set_busy(true);
    show_password_form(false);
    lv_label_set_text(status, "Connecting...");
}

static void choose_network(lv_event_t *event)
{
    if (busy) return;
    selected = lv_event_get_user_data(event);
    if (network_access(selected->authmode) == NO_PASSWORD) {
        connect_selected(event);
        selected = NULL;
        return;
    }
    lv_label_set_text_fmt(status, "Password for %s", selected->ssid);
    show_password_form(true);
}

static void display_scan(wifi_ap_record_t *records, uint16_t count, const char *connected)
{
    lv_obj_clean(list);
    free(networks);
    networks = records;
    unsigned rows = 0;
    for (uint16_t i = 0; i < count; i++) {
        wifi_ap_record_t *ap = &records[i];
        if (!ap->ssid[0]) continue;
        bool duplicate = false;
        for (uint16_t j = 0; j < i && !duplicate; j++) {
            duplicate = ap->authmode == records[j].authmode &&
                        strcmp((const char *)ap->ssid, (const char *)records[j].ssid) == 0;
        }
        if (duplicate) continue;
        lv_obj_t *row = lv_list_add_button(list, NULL, (const char *)ap->ssid);
        lv_obj_set_height(row, 54);
        network_access_t access = network_access(ap->authmode);
        if (access != UNSUPPORTED) {
            lv_obj_add_event_cb(row, choose_network, LV_EVENT_CLICKED, ap);
            lv_label_set_text(lv_label_create(row), access == NO_PASSWORD ? "Open" : "Password");
        } else {
            lv_obj_add_state(row, LV_STATE_DISABLED);
            lv_label_set_text(lv_label_create(row), "Unsupported");
        }
        rows++;
    }
    lv_obj_scroll_to_y(list, 0, LV_ANIM_OFF);
    if (connected[0]) lv_label_set_text_fmt(status, "Connected to %s", connected);
    else lv_label_set_text(status, rows ? "Choose a network" : "No networks found. Tap Rescan.");
}

static void scan_worker(void *arg)
{
    wifi_ap_record_t *records = NULL;
    uint16_t count = 0;
    esp_err_t err = wifi_station_scan(&records, &count);
    wifi_ap_record_t current = {0};
    if (err == ESP_OK && esp_wifi_sta_get_ap_info(&current) != ESP_OK) current.ssid[0] = 0;
    if (bsp_display_lock(-1)) {
        set_busy(false);
        if (err == ESP_OK) {
            display_scan(records, count, (const char *)current.ssid);
        } else {
            lv_label_set_text(status, "Scan failed. Tap Rescan to retry.");
        }
        bsp_display_unlock();
    } else {
        free(records);
    }
    vTaskDelete(NULL);
}

static void scan(lv_event_t *event)
{
    if (busy) return;
    if (xTaskCreate(scan_worker, "wifi_scan", 6144, NULL, 4, NULL) == pdPASS) {
        set_busy(true);
        lv_label_set_text(status, "Scanning for networks...");
    } else {
        lv_label_set_text(status, "Could not start scan. Tap Rescan to retry.");
    }
}

static void create_picker(void)
{
    picker = lv_obj_create(NULL);
    lv_obj_remove_flag(picker, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_t *back_button = button(picker, LV_SYMBOL_LEFT "  Back", back);
    lv_obj_align(back_button, LV_ALIGN_TOP_LEFT, 16, 16);
    lv_obj_t *title = lv_label_create(picker);
    lv_label_set_text(title, "Wi-Fi");
    lv_obj_set_style_text_font(title, &lv_font_montserrat_32, 0);
    lv_obj_align(title, LV_ALIGN_TOP_MID, 0, 20);
    rescan = button(picker, LV_SYMBOL_REFRESH "  Rescan", scan);
    lv_obj_align(rescan, LV_ALIGN_TOP_RIGHT, -16, 16);

    status = lv_label_create(picker);
    lv_obj_set_width(status, lv_pct(92));
    lv_obj_align(status, LV_ALIGN_TOP_MID, 0, 74);
    list = lv_list_create(picker);
    lv_obj_set_size(list, lv_pct(94), lv_pct(72));
    lv_obj_align(list, LV_ALIGN_BOTTOM_MID, 0, -12);

    password = lv_textarea_create(picker);
    lv_textarea_set_one_line(password, true);
    lv_textarea_set_password_mode(password, true);
    lv_textarea_set_placeholder_text(password, "Password");
    lv_textarea_set_max_length(password, 64);
    lv_obj_set_size(password, lv_pct(92), 52);
    lv_obj_align(password, LV_ALIGN_TOP_MID, 0, 127);
    connect_button = button(picker, "Connect", connect_selected);
    lv_obj_align(connect_button, LV_ALIGN_TOP_RIGHT, -20, 183);
    keyboard = lv_keyboard_create(picker);
    lv_obj_set_size(keyboard, lv_pct(100), lv_pct(49));
    lv_obj_align(keyboard, LV_ALIGN_BOTTOM_MID, 0, 0);
    lv_keyboard_set_textarea(keyboard, password);
    lv_obj_add_event_cb(password, connect_selected, LV_EVENT_READY, NULL);
    lv_obj_add_event_cb(keyboard, back, LV_EVENT_CANCEL, NULL);
    show_password_form(false);
}

void wifi_picker_open(lv_event_t *event)
{
    settings_screen = lv_screen_active();
    if (!picker) create_picker();
    lv_screen_load(picker);
    scan(event);
}
