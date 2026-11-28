#include "wifi_station.h"

#include <stdlib.h>
#include <string.h>
#include "esp_check.h"
#include "esp_event.h"
#include "esp_netif.h"
#include "esp_netif_sntp.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/task.h"
#include "nvs.h"
#include "nvs_flash.h"

#define TAG "wifi_station"
#define STARTED BIT0
#define DISCONNECTED BIT1
#define GOT_IP BIT2
#define PICKER_REQUESTED BIT3
#define BOOT_DONE BIT4
#define PROFILE_NAMESPACE "mosaic_wifi"
#define PROFILE_KEY "last_good_v1"

// Fixed on-flash format, independent of ESP-IDF's wifi_config_t layout.
typedef struct {
    uint8_t ssid[32];
    uint8_t password[64];
    uint8_t authmode;
} saved_network_t;

static EventGroupHandle_t events;
static esp_netif_t *station;
static bool initialized;
static bool running;

static esp_err_t load_network(wifi_config_t *config)
{
    nvs_handle_t handle;
    esp_err_t err = nvs_open(PROFILE_NAMESPACE, NVS_READONLY, &handle);
    if (err != ESP_OK) return err;
    saved_network_t profile;
    size_t size = sizeof(profile);
    err = nvs_get_blob(handle, PROFILE_KEY, &profile, &size);
    nvs_close(handle);
    if (err != ESP_OK) return err;
    if (size != sizeof(profile) || !profile.ssid[0] || profile.authmode >= WIFI_AUTH_MAX) {
        return ESP_ERR_INVALID_RESPONSE;
    }
    memcpy(config->sta.ssid, profile.ssid, sizeof(profile.ssid));
    memcpy(config->sta.password, profile.password, sizeof(profile.password));
    config->sta.threshold.authmode = profile.authmode;
    return ESP_OK;
}

static esp_err_t save_network(const wifi_config_t *config)
{
    nvs_handle_t handle;
    esp_err_t err = nvs_open(PROFILE_NAMESPACE, NVS_READWRITE, &handle);
    if (err != ESP_OK) return err;
    saved_network_t profile = { .authmode = config->sta.threshold.authmode };
    memcpy(profile.ssid, config->sta.ssid, sizeof(profile.ssid));
    memcpy(profile.password, config->sta.password, sizeof(profile.password));
    err = nvs_set_blob(handle, PROFILE_KEY, &profile, sizeof(profile));
    if (err == ESP_OK) err = nvs_commit(handle);
    nvs_close(handle);
    return err;
}

static void sync_clock(void)
{
    static bool configured;
    esp_err_t err;
    if (configured) {
        err = esp_netif_sntp_start();
    } else {
        esp_sntp_config_t config = ESP_NETIF_SNTP_DEFAULT_CONFIG("pool.ntp.org");
        config.wait_for_sync = false;
        err = esp_netif_sntp_init(&config);
        configured = err == ESP_OK;
    }
    if (err != ESP_OK) ESP_LOGW(TAG, "Could not start time sync (%s)", esp_err_to_name(err));
}

static void station_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_START) {
        xEventGroupSetBits(events, STARTED);
    } else if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        xEventGroupClearBits(events, GOT_IP);
        xEventGroupSetBits(events, DISCONNECTED);
    } else if (base == WIFI_EVENT && id == WIFI_EVENT_STA_STOP) {
        xEventGroupClearBits(events, GOT_IP);
    } else if (base == IP_EVENT && (id == IP_EVENT_STA_GOT_IP || id == IP_EVENT_STA_LOST_IP) &&
               ((ip_event_got_ip_t *)data)->esp_netif == station) {
        if (id == IP_EVENT_STA_GOT_IP) {
            xEventGroupSetBits(events, GOT_IP);
            sync_clock();
        } else {
            xEventGroupClearBits(events, GOT_IP);
        }
    }
}

bool wifi_station_is_connected(void)
{
    return events && (xEventGroupGetBits(events) & GOT_IP);
}

static esp_err_t initialize(void)
{
    if (initialized) return ESP_OK;
    ESP_RETURN_ON_ERROR(nvs_flash_init(), TAG, "NVS initialization failed");
    ESP_RETURN_ON_ERROR(esp_netif_init(), TAG, "Network initialization failed");
    esp_err_t err = esp_event_loop_create_default();
    if (err != ESP_OK && err != ESP_ERR_INVALID_STATE) return err;
    if (!station) station = esp_netif_create_default_wifi_sta();
    if (!station) return ESP_ERR_NO_MEM;
    wifi_init_config_t init = WIFI_INIT_CONFIG_DEFAULT();
    ESP_RETURN_ON_ERROR(esp_wifi_init(&init), TAG, "Wi-Fi initialization failed");
    err = esp_wifi_set_storage(WIFI_STORAGE_FLASH);
    if (err == ESP_OK) err = esp_wifi_set_mode(WIFI_MODE_STA);
    if (err == ESP_OK) {
        err = esp_event_handler_register(ESP_EVENT_ANY_BASE, ESP_EVENT_ANY_ID, station_event, NULL);
    }
    if (err != ESP_OK) {
        esp_wifi_deinit();
        return err;
    }
    initialized = true;
    return ESP_OK;
}

static esp_err_t start_station(void)
{
    if (running) return ESP_OK;
    xEventGroupClearBits(events, STARTED);
    ESP_RETURN_ON_ERROR(esp_wifi_start(), TAG, "Wi-Fi start failed");
    running = true;
    if (xEventGroupWaitBits(events, STARTED, pdTRUE, pdFALSE, pdMS_TO_TICKS(5000)) & STARTED) {
        return ESP_OK;
    }
    running = esp_wifi_stop() != ESP_OK;
    return ESP_ERR_TIMEOUT;
}

// Boot owns the station until it finishes or yields to the first picker worker.
static void wait_for_boot(void)
{
    if (!(xEventGroupGetBits(events) & BOOT_DONE)) {
        xEventGroupSetBits(events, PICKER_REQUESTED);
        xEventGroupWaitBits(events, BOOT_DONE, pdFALSE, pdTRUE, portMAX_DELAY);
    }
}

esp_err_t wifi_station_scan(wifi_ap_record_t **records, uint16_t *count)
{
    wait_for_boot();
    ESP_RETURN_ON_ERROR(initialize(), TAG, "Wi-Fi unavailable");
    ESP_RETURN_ON_ERROR(start_station(), TAG, "Station unavailable");
    ESP_RETURN_ON_ERROR(esp_wifi_scan_start(NULL, true), TAG, "Scan failed");

    uint16_t found = 0;
    esp_err_t err = esp_wifi_scan_get_ap_num(&found);
    wifi_ap_record_t *result = NULL;
    if (err == ESP_OK && found > 0) {
        result = calloc(found, sizeof(*result));
        err = result ? esp_wifi_scan_get_ap_records(&found, result) : ESP_ERR_NO_MEM;
    }
    if (err != ESP_OK || found == 0) esp_wifi_clear_ap_list();
    if (err != ESP_OK) {
        free(result);
        return err;
    }
    *records = result;
    *count = found;
    return ESP_OK;
}

static esp_err_t connect_station(wifi_config_t *config, EventBits_t cancel_bit)
{
    // Restart before switching networks so a disconnect from the old station
    // is delivered before the new STA_START, and cannot fail the new attempt.
    if (running) {
        ESP_RETURN_ON_ERROR(esp_wifi_stop(), TAG, "Could not leave previous network");
        running = false;
    }
    config->sta.sae_pwe_h2e = WPA3_SAE_PWE_BOTH;
    config->sta.owe_enabled = config->sta.threshold.authmode == WIFI_AUTH_OWE;
    ESP_RETURN_ON_ERROR(esp_wifi_set_config(WIFI_IF_STA, config), TAG, "Invalid station configuration");
    ESP_RETURN_ON_ERROR(start_station(), TAG, "Station unavailable");
    if (xEventGroupGetBits(events) & cancel_bit) return ESP_ERR_INVALID_STATE;
    xEventGroupClearBits(events, DISCONNECTED | GOT_IP);
    ESP_RETURN_ON_ERROR(esp_wifi_connect(), TAG, "Could not start connecting");
    EventBits_t outcome = xEventGroupWaitBits(events, DISCONNECTED | GOT_IP | cancel_bit, pdFALSE, pdFALSE,
                                              pdMS_TO_TICKS(30000));
    if (outcome & DISCONNECTED) return ESP_FAIL;
    if (outcome & GOT_IP) return ESP_OK;
    // Finish the attempt before another worker can start a scan or join.
    ESP_RETURN_ON_ERROR(esp_wifi_stop(), TAG, "Could not stop connection attempt");
    running = false;
    return outcome & cancel_bit ? ESP_ERR_INVALID_STATE : ESP_ERR_TIMEOUT;
}

static void boot_worker(void *arg)
{
    esp_err_t err = initialize();
    if (err == ESP_OK) {
        wifi_config_t config = {0};
        err = load_network(&config);
        if (err == ESP_OK) {
            err = connect_station(&config, PICKER_REQUESTED);
        } else {
            if (err != ESP_ERR_NVS_NOT_FOUND) {
                ESP_LOGW(TAG, "Could not read saved Wi-Fi network (%s)", esp_err_to_name(err));
            }
            err = start_station();
        }
    }
    if (err != ESP_OK && !(xEventGroupGetBits(events) & PICKER_REQUESTED)) {
        ESP_LOGW(TAG, "Wi-Fi startup did not complete (%s)", esp_err_to_name(err));
    }
    xEventGroupSetBits(events, BOOT_DONE);
    vTaskDelete(NULL);
}

void wifi_station_start_at_boot(void)
{
    static StaticEventGroup_t event_storage;
    events = xEventGroupCreateStatic(&event_storage);
    if (xTaskCreate(boot_worker, "wifi_boot", 6144, NULL, 4, NULL) != pdPASS) {
        ESP_LOGW(TAG, "Could not start Wi-Fi at boot");
        xEventGroupSetBits(events, BOOT_DONE);
    }
}

esp_err_t wifi_station_join(wifi_config_t *config, bool *saved)
{
    *saved = false;
    wait_for_boot();
    ESP_RETURN_ON_ERROR(initialize(), TAG, "Wi-Fi unavailable");
    // set_config writes immediately in FLASH mode. Stage unverified credentials
    // in RAM so even a power loss during association preserves the last good network.
    ESP_RETURN_ON_ERROR(esp_wifi_set_storage(WIFI_STORAGE_RAM), TAG, "Could not stage network");
    esp_err_t err = connect_station(config, 0);
    if (err == ESP_OK) {
        esp_err_t save_err = save_network(config);
        *saved = save_err == ESP_OK;
        if (!*saved) ESP_LOGW(TAG, "Could not save Wi-Fi network (%s)", esp_err_to_name(save_err));
    }
    ESP_ERROR_CHECK_WITHOUT_ABORT(esp_wifi_set_storage(WIFI_STORAGE_FLASH));
    return err;
}
