#pragma once

#include "esp_wifi.h"

// Call once before creating the UI. Reconnection runs in a background task.
void wifi_station_start_at_boot(void);
// True while the station has a Wi-Fi connection with an assigned IP address.
bool wifi_station_is_connected(void);

// Picker calls block and run on a single worker at a time.
// The caller owns the records returned by a successful scan.
esp_err_t wifi_station_scan(wifi_ap_record_t **records, uint16_t *count);
// A successful connection can outlive a failed NVS write. Report both outcomes.
esp_err_t wifi_station_join(wifi_config_t *config, bool *saved);
