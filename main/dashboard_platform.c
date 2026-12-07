#include "dashboard_platform.h"

#include <stdint.h>
#include <stdlib.h>
#include <time.h>
#include "bsp/esp_mosaico.h"
#include "esp_crt_bundle.h"
#include "esp_http_client.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "wifi_station.h"
#include "wifi_picker.h"

// The home tile and its Rust model live for the life of the display.
extern void *mosaic_home_create(lv_obj_t *home, lv_obj_t *settings, lv_event_cb_t open_wifi);
extern void mosaic_home_tick(void *model);
extern void mosaic_weather_worker(void *model);
extern void mosaic_draw_weather(lv_layer_t *layer, int32_t x, int32_t y, uint32_t symbol);

static const lv_font_t *clock_font;
static const lv_font_t *temperature_font;

void dashboard_style_home(lv_obj_t *tile, uint32_t background, uint32_t foreground)
{
    lv_obj_set_style_bg_color(tile, lv_color_hex(background), 0);
    lv_obj_set_style_bg_opa(tile, LV_OPA_COVER, 0);
    lv_obj_set_style_text_color(tile, lv_color_hex(foreground), 0);
}

void dashboard_load_fonts(const uint8_t *data, size_t size)
{
    clock_font = lv_tiny_ttf_create_data(data, size, 162);
    temperature_font = lv_tiny_ttf_create_data(data, size, 82);
}

lv_obj_t *dashboard_group(lv_obj_t *parent, int32_t x, int32_t y, int32_t w, int32_t h)
{
    lv_obj_t *group = lv_obj_create(parent);
    lv_obj_remove_style_all(group);
    lv_obj_remove_flag(group, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
    lv_obj_set_size(group, w, h);
    lv_obj_set_pos(group, x, y);
    return group;
}

lv_obj_t *dashboard_label(lv_obj_t *parent, int32_t x, int32_t y, int32_t width,
                          int32_t size, uint32_t color, bool right)
{
    const lv_font_t *font = LV_FONT_DEFAULT;
    if (size == 14) font = &lv_font_montserrat_14;
    if (size == 32) font = &lv_font_montserrat_32;
    if (size == 162) font = clock_font;
    if (size == 82) font = temperature_font;
    lv_obj_t *label = lv_label_create(parent);
    lv_label_set_text_static(label, "");
    lv_obj_set_style_text_font(label, font ? font : &lv_font_montserrat_32, 0);
    lv_obj_set_style_text_color(label, lv_color_hex(color), 0);
    lv_obj_set_style_text_align(label, right ? LV_TEXT_ALIGN_RIGHT : LV_TEXT_ALIGN_LEFT, 0);
    lv_label_set_long_mode(label, LV_LABEL_LONG_MODE_CLIP);
    lv_label_set_recolor(label, true);
    lv_obj_set_width(label, width);
    lv_obj_set_pos(label, x, y);
    return label;
}

void dashboard_set_visible(lv_obj_t *obj, bool visible)
{
    lv_obj_set_flag(obj, LV_OBJ_FLAG_HIDDEN, !visible);
}

static void draw_weather(lv_event_t *event)
{
    lv_obj_t *icon = lv_event_get_current_target(event);
    lv_area_t area;
    lv_obj_get_coords(icon, &area);
    mosaic_draw_weather(lv_event_get_layer(event), area.x1, area.y1,
                        (uintptr_t)lv_obj_get_user_data(icon));
}

lv_obj_t *dashboard_weather_icon(lv_obj_t *parent, int32_t x, int32_t y)
{
    lv_obj_t *icon = dashboard_group(parent, x, y, 76, 68);
    lv_obj_add_event_cb(icon, draw_weather, LV_EVENT_DRAW_MAIN_END, NULL);
    return icon;
}

void dashboard_set_symbol(lv_obj_t *icon, uint32_t symbol)
{
    lv_obj_set_user_data(icon, (void *)(uintptr_t)symbol);
    lv_obj_invalidate(icon);
}

void dashboard_round_rect(lv_layer_t *layer, int32_t x, int32_t y, int32_t w,
                          int32_t h, int32_t radius, uint32_t rgb)
{
    lv_draw_rect_dsc_t shape;
    lv_draw_rect_dsc_init(&shape);
    shape.bg_color = lv_color_hex(rgb);
    shape.bg_opa = LV_OPA_COVER;
    shape.radius = radius;
    lv_area_t area = {x, y, x + w - 1, y + h - 1};
    lv_draw_rect(layer, &shape, &area);
}

void dashboard_stroke(lv_layer_t *layer, int32_t x1, int32_t y1, int32_t x2,
                      int32_t y2, int32_t width, uint32_t rgb)
{
    lv_draw_line_dsc_t line;
    lv_draw_line_dsc_init(&line);
    line.p1 = (lv_point_precise_t){x1, y1};
    line.p2 = (lv_point_precise_t){x2, y2};
    line.color = lv_color_hex(rgb);
    line.width = width;
    line.round_start = line.round_end = true;
    lv_draw_line(layer, &line);
}

typedef struct { int32_t date, weekday, hour, minute; } dashboard_clock_t;

bool dashboard_clock_read(dashboard_clock_t *out)
{
    time_t now = time(NULL);
    struct tm t;
    if (!localtime_r(&now, &t) || t.tm_year < 124) return false;
    *out = (dashboard_clock_t){
        (t.tm_year + 1900) * 10000 + (t.tm_mon + 1) * 100 + t.tm_mday,
        t.tm_wday, t.tm_hour, t.tm_min
    };
    return true;
}

int dashboard_https_get(const char *url, char *buffer, int capacity)
{
    if (!wifi_station_is_connected()) return -1;
    esp_http_client_config_t config = {
        .url = url,
        .crt_bundle_attach = esp_crt_bundle_attach,
        .timeout_ms = 8000,
        .disable_auto_redirect = true,
    };
    esp_http_client_handle_t client = esp_http_client_init(&config);
    if (!client) return -1;
    int used = 0;
    bool complete = false;
    if (esp_http_client_open(client, 0) == ESP_OK) {
        int64_t length = esp_http_client_fetch_headers(client);
        if (esp_http_client_get_status_code(client) == 200 && length >= 0 && length <= capacity) {
            while (used < capacity && wifi_station_is_connected()) {
                int received = esp_http_client_read(client, buffer + used, capacity - used);
                if (received <= 0) break;
                used += received;
                if (esp_http_client_is_complete_data_received(client)) break;
            }
            complete = esp_http_client_is_complete_data_received(client);
        }
    }
    esp_http_client_cleanup(client);
    if (!complete) ESP_LOGW("weather", "Forecast request did not complete");
    return complete ? used : -1;
}

static void weather_task(void *model)
{
    mosaic_weather_worker(model);
    vTaskDelete(NULL);
}

bool dashboard_start_fetch(void *model)
{
    return xTaskCreate(weather_task, "weather", 12288, model, 3, NULL) == pdPASS;
}

static void update_home(lv_timer_t *timer)
{
    mosaic_home_tick(lv_timer_get_user_data(timer));
}

void dashboard_install(lv_obj_t *home, lv_obj_t *settings)
{
    void *model = mosaic_home_create(home, settings, wifi_picker_open);
    mosaic_home_tick(model);
    lv_timer_create(update_home, 500, model);
}
