#include <stddef.h>
#include <stdint.h>
#include "bsp/esp_mosaico.h"
#include "esp_log.h"
#include "wifi_picker.h"
#include "wifi_station.h"
#include "dashboard_platform.h"

extern int mosaic_demo(void);

static void draw_wifi_slash(lv_event_t *event)
{
    lv_area_t area;
    lv_obj_get_coords(lv_event_get_current_target(event), &area);
    lv_layer_t *layer = lv_event_get_layer(event);
    lv_draw_line_dsc_t slash;
    lv_draw_line_dsc_init(&slash);
    slash.p1 = (lv_point_precise_t){area.x1 + 4, area.y1 + 3};
    slash.p2 = (lv_point_precise_t){area.x2 - 4, area.y2 - 4};
    slash.round_start = slash.round_end = true;
    slash.color = lv_color_hex(0x201914);
    slash.width = 6;
    lv_draw_line(layer, &slash);
    slash.color = lv_color_hex(0xf9f5ef);
    slash.width = 3;
    lv_draw_line(layer, &slash);
}

static void refresh_wifi_icon(lv_timer_t *timer)
{
    lv_obj_set_flag(lv_timer_get_user_data(timer), LV_OBJ_FLAG_HIDDEN, wifi_station_is_connected());
}

static void delete_wifi_icon_timer(lv_event_t *event)
{
    lv_timer_delete(lv_event_get_user_data(event));
}

static void add_offline_icon(lv_obj_t *home)
{
    lv_obj_t *icon = lv_label_create(home);
    lv_label_set_text_static(icon, LV_SYMBOL_WIFI);
    lv_obj_set_style_text_font(icon, &lv_font_montserrat_32, 0);
    lv_obj_align(icon, LV_ALIGN_TOP_RIGHT, -24, 20);
    lv_obj_add_event_cb(icon, draw_wifi_slash, LV_EVENT_DRAW_MAIN_END, NULL);
    lv_obj_set_flag(icon, LV_OBJ_FLAG_HIDDEN, wifi_station_is_connected());
    lv_timer_t *timer = lv_timer_create(refresh_wifi_icon, 500, icon);
    if (timer) lv_obj_add_event_cb(icon, delete_wifi_icon_timer, LV_EVENT_DELETE, timer);
}

int board_show(void)
{
    bsp_display_config_t config = BSP_DISPLAY_DEFAULT_CONFIG();
    // The BSP configures the QSPI bus for eight full-width RGB565 rows per transfer.
    config.buffer_height = 8;
    config.tear_avoid_mode = ESP_LV_ADAPTER_TEAR_AVOID_MODE_NONE;
    lv_display_t *display = bsp_display_start_with_config(&config);
    if (!display || !bsp_display_lock(-1)) {
        ESP_LOGE("mosaic", "Could not start or lock the display");
        return ESP_FAIL;
    }

    lv_obj_t *pages = lv_tileview_create(lv_display_get_screen_active(display));
    lv_obj_set_scrollbar_mode(pages, LV_SCROLLBAR_MODE_OFF);
    lv_obj_t *home = lv_tileview_add_tile(pages, 0, 0, LV_DIR_BOTTOM);
    lv_obj_t *settings = lv_tileview_add_tile(pages, 0, 1, LV_DIR_TOP);
    lv_obj_remove_flag(home, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_remove_flag(settings, LV_OBJ_FLAG_SCROLLABLE);
    dashboard_install(home);
    add_offline_icon(home);

    lv_obj_t *title = lv_label_create(settings);
    lv_label_set_text(title, "Settings");
    lv_obj_set_style_text_font(title, &lv_font_montserrat_32, 0);
    lv_obj_align(title, LV_ALIGN_TOP_LEFT, 24, 24);
    lv_obj_t *wifi = lv_list_create(settings);
    lv_obj_set_size(wifi, lv_pct(90), LV_SIZE_CONTENT);
    lv_obj_align(wifi, LV_ALIGN_TOP_MID, 0, 92);
    lv_obj_remove_flag(wifi, LV_OBJ_FLAG_SCROLLABLE);
    lv_obj_t *row = lv_list_add_button(wifi, LV_SYMBOL_WIFI, "Wi-Fi");
    lv_obj_set_height(row, 62);
    lv_obj_add_event_cb(row, wifi_picker_open, LV_EVENT_CLICKED, NULL);
    lv_obj_t *hint = lv_label_create(settings);
    lv_label_set_text(hint, LV_SYMBOL_DOWN "  Swipe down for Home");
    lv_obj_align(hint, LV_ALIGN_BOTTOM_MID, 0, -26);
    bsp_display_unlock();
    return ESP_OK;
}

void *board_open_speaker(uint32_t sample_rate, int volume)
{
    esp_codec_dev_handle_t speaker = bsp_audio_codec_speaker_init();
    esp_codec_dev_sample_info_t format = {
        .sample_rate = sample_rate,
        .bits_per_sample = 16,
        .channel = 2,
    };
    if (!speaker || esp_codec_dev_open(speaker, &format) != ESP_CODEC_DEV_OK) {
        ESP_LOGE("mosaic", "Could not open the speaker");
        return NULL;
    }
    if (esp_codec_dev_set_out_vol(speaker, volume) != ESP_CODEC_DEV_OK) {
        ESP_LOGE("mosaic", "Could not set the speaker volume");
        esp_codec_dev_close(speaker);
        return NULL;
    }
    return speaker;
}

int board_write(void *speaker, int16_t *samples, size_t bytes)
{
    return esp_codec_dev_write(speaker, samples, (int)bytes);
}

int board_close_speaker(void *speaker)
{
    return esp_codec_dev_close(speaker);
}

void app_main(void)
{
    wifi_station_start_at_boot();
    int status = mosaic_demo();
    if (status != 0) {
        ESP_LOGE("mosaic", "Demo failed (status %d)", status);
    }
}
