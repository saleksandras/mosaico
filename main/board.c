#include <stddef.h>
#include <stdint.h>
#include "bsp/esp_mosaico.h"
#include "esp_log.h"

extern int mosaic_demo(void);

int board_show(const char *text)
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

    lv_obj_t *screen = lv_display_get_screen_active(display);
    lv_obj_set_style_bg_color(screen, lv_color_white(), 0);
    lv_obj_set_style_bg_opa(screen, LV_OPA_COVER, 0);
    lv_obj_t *label = lv_label_create(screen);
    lv_label_set_text(label, text);
    lv_obj_set_style_text_color(label, lv_color_black(), 0);
    lv_obj_set_style_text_font(label, &lv_font_montserrat_32, 0);
    lv_obj_center(label);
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
    int status = mosaic_demo();
    if (status != 0) {
        ESP_LOGE("mosaic", "Demo failed (status %d)", status);
    }
}
