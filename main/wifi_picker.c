#include "wifi_picker.h"

#include <stdlib.h>
#include <string.h>
#include "bsp/esp_mosaico.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "wifi_station.h"

// Rust owns the layout. These handles let the existing picker drive its controls.
typedef struct {
    lv_obj_t *screen, *rescan, *status, *list, *password, *keyboard, *connect;
} picker_widgets_t;

static picker_widgets_t ui;
static lv_obj_t *settings_screen;
static uint16_t network_count;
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

extern picker_widgets_t mosaic_wifi_picker_create(lv_event_cb_t back, lv_event_cb_t scan, lv_event_cb_t join);
// Keep ESP-IDF's target-dependent AP record layout on this side of the ABI.
typedef struct {
    const wifi_ap_record_t *record;
    const char *ssid;
    const uint8_t *bssid;
    uint32_t authmode;
    bool password_required, supported;
} picker_network_t;

picker_network_t wifi_picker_network_at(const wifi_ap_record_t *records, uint16_t index)
{
    const wifi_ap_record_t *ap = &records[index];
    network_access_t access = network_access(ap->authmode);
    return (picker_network_t){ ap, (const char *)ap->ssid, ap->bssid, ap->authmode,
                               access == PERSONAL_PASSWORD, access != UNSUPPORTED };
}

extern bool mosaic_wifi_picker_networks(lv_obj_t *list, const wifi_ap_record_t *records, uint16_t count,
                                        const wifi_ap_record_t *connected, lv_event_cb_t choose);
static void display_networks(void);

static void set_busy(bool value)
{
    busy = value;
    lv_obj_set_state(ui.rescan, LV_STATE_DISABLED, value);
    lv_obj_set_flag(ui.list, LV_OBJ_FLAG_HIDDEN, value || !lv_obj_get_child_count(ui.list));
}

static void show_password_form(bool visible)
{
    lv_obj_set_flag(ui.password, LV_OBJ_FLAG_HIDDEN, !visible);
    lv_obj_set_flag(ui.keyboard, LV_OBJ_FLAG_HIDDEN, !visible);
    lv_obj_set_flag(ui.connect, LV_OBJ_FLAG_HIDDEN, !visible);
    lv_obj_set_flag(ui.list, LV_OBJ_FLAG_HIDDEN, visible || busy);
    lv_obj_set_flag(ui.rescan, LV_OBJ_FLAG_HIDDEN, visible);
    lv_textarea_set_text(ui.password, "");
    if (!visible) selected = NULL;
}

static void back(lv_event_t *event)
{
    if (!lv_obj_has_flag(ui.password, LV_OBJ_FLAG_HIDDEN)) {
        show_password_form(false);
        lv_label_set_text(ui.status, "Choose a network");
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
        display_networks();
        if (err == ESP_OK) {
            lv_label_set_text_fmt(ui.status, saved ? "Connected to %s" : "Connected to %s. Could not save network.", ssid);
        } else if (err == ESP_ERR_TIMEOUT) {
            lv_label_set_text(ui.status, "Connection timed out. Choose a network to retry.");
        } else {
            lv_label_set_text(ui.status, "Could not connect. Choose a network to retry.");
        }
        bsp_display_unlock();
    }
    vTaskDelete(NULL);
}

static void connect_selected(lv_event_t *event)
{
    if (busy || !selected) return;
    const char *text = lv_textarea_get_text(ui.password);
    size_t length = strlen(text);
    if (network_access(selected->authmode) == PERSONAL_PASSWORD && length == 0) {
        lv_label_set_text(ui.status, "Enter the network password");
        return;
    }
    wifi_config_t *config = calloc(1, sizeof(*config));
    if (!config) {
        lv_label_set_text(ui.status, "Insufficient memory. Please retry.");
        return;
    }
    if (length > sizeof(config->sta.password)) {
        free(config);
        lv_label_set_text(ui.status, "Password exceeds 64 bytes");
        return;
    }
    memcpy(config->sta.ssid, selected->ssid, sizeof(config->sta.ssid));
    memcpy(config->sta.password, text, length);
    config->sta.threshold.authmode = selected->authmode;
    if (xTaskCreate(join_worker, "wifi_join", 6144, config, 4, NULL) != pdPASS) {
        memset(config, 0, sizeof(*config));
        free(config);
        lv_label_set_text(ui.status, "Could not start connection. Please retry.");
        return;
    }
    set_busy(true);
    show_password_form(false);
    lv_label_set_text(ui.status, "Connecting...");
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
    lv_label_set_text_fmt(ui.status, "Password for %s", selected->ssid);
    show_password_form(true);
}

static void display_networks(void)
{
    wifi_ap_record_t current = {0};
    bool connected = wifi_station_is_connected() && esp_wifi_sta_get_ap_info(&current) == ESP_OK;
    bool rows = mosaic_wifi_picker_networks(ui.list, networks, network_count,
                                            connected ? &current : NULL, choose_network);
    if (connected) lv_label_set_text_fmt(ui.status, "Connected to %s", current.ssid);
    else lv_label_set_text(ui.status, rows ? "Choose a network" : "No networks found. Tap Rescan.");
}

static void scan_worker(void *arg)
{
    wifi_ap_record_t *records = NULL;
    uint16_t count = 0;
    esp_err_t err = wifi_station_scan(&records, &count);
    if (bsp_display_lock(-1)) {
        set_busy(false);
        if (err == ESP_OK) {
            wifi_ap_record_t *previous = networks;
            networks = records;
            network_count = count;
            display_networks();
            free(previous);
        } else {
            display_networks();
            lv_label_set_text(ui.status, "Scan failed. Tap Rescan to retry.");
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
        lv_label_set_text(ui.status, "Scanning for networks...");
    } else {
        lv_label_set_text(ui.status, "Could not start scan. Tap Rescan to retry.");
    }
}

void wifi_picker_open(lv_event_t *event)
{
    settings_screen = lv_screen_active();
    if (!ui.screen) {
        ui = mosaic_wifi_picker_create(back, scan, connect_selected);
        show_password_form(false);
    }
    lv_screen_load(ui.screen);
    scan(event);
}
