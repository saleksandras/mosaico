idf_component_register(SRCS "board.c" "dashboard_platform.c" "wifi_picker.c" "wifi_station.c"
    PRIV_REQUIRES esp-mosaico-bsp mosaico_module_camera mosaico_nand_storage espressif__esp_new_jpeg
                  esp_wifi esp_netif esp_event nvs_flash nvs_sec_provider efuse esp_partition
                  esp_http_client tcp_transport esp-tls mbedtls esp_timer)

# Only the selected voice key partition uses secure_init_partition. Automatic default-partition
# encryption can burn an eFuse on boot and reinterpret the existing Wi-Fi NVS.
if(NOT CONFIG_IDF_TARGET_ESP32S31 OR CONFIG_NVS_ENCRYPTION OR CONFIG_EFUSE_VIRTUAL OR NOT CONFIG_SOC_HMAC_SUPPORTED OR NOT CONFIG_MBEDTLS_HARDWARE_AES)
    message(FATAL_ERROR "Mosaic requires a real HMAC peripheral and explicit voice_keys initialization. Disable automatic default NVS encryption and virtual eFuses.")
endif()
# The Rust server binding matches the pinned ESP-IDF 6.2 esp_tls_cfg_server_t.
if(NOT CONFIG_ESP_TLS_USING_MBEDTLS OR NOT CONFIG_MBEDTLS_TLS_SERVER OR
   NOT CONFIG_MBEDTLS_SSL_PROTO_TLS1_2 OR NOT CONFIG_MBEDTLS_KEY_EXCHANGE_ECDHE_ECDSA OR
   NOT CONFIG_MBEDTLS_GCM_C OR NOT CONFIG_MBEDTLS_ECP_DP_SECP256R1_ENABLED OR
   CONFIG_ESP_TLS_SERVER_MIN_AUTH_MODE_OPTIONAL OR CONFIG_ESP_TLS_SERVER_SESSION_TICKETS OR
   CONFIG_ESP_TLS_SERVER_CERT_SELECT_HOOK OR CONFIG_ESP_TLS_PSK_VERIFICATION)
    message(FATAL_ERROR "Use the stock Mosaic ESP-TLS server configuration or update the Rust server binding.")
endif()

idf_component_get_property(lvgl_dir lvgl__lvgl COMPONENT_DIR)
set(transcript_font "${lvgl_dir}/scripts/built_in_font/Montserrat-Medium.ttf")

find_program(CARGO cargo REQUIRED)
set(rust_target riscv32imafc-unknown-none-elf)
set(cargo_dir "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(rust_lib "${cargo_dir}/${rust_target}/release/libmosaic.a")
add_custom_command(
    OUTPUT "${rust_lib}"
    COMMAND "${CMAKE_COMMAND}" -E env "MOSAIC_TRANSCRIPT_FONT=${transcript_font}"
            "${CARGO}" build --release --locked --target "${rust_target}"
            --target-dir "${cargo_dir}" --manifest-path "${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml"
    DEPENDS Cargo.toml Cargo.lock demo.rs lvgl.rs ai_button.rs audio.rs audio/inhaling.pcm audio/exhaling.pcm
            angle_game.rs angle_screen.rs breathing.rs breathing_recording.rs breathing_page.html breathing_screen.rs camera.rs camera_screen.rs photo_store.rs photo_jpeg.rs dashboard.rs face.rs motion.rs voice.rs whisper.rs openai.rs tls.rs
            flights/mod.rs flights/settings.rs flights/ui.rs flights/api.rs flights/alerts.rs flights/routes.rs device.rs pairing.rs pairing/https.rs pairing/certificate.rs
            calendar/mod.rs calendar/ical.rs calendar/recurrence.rs calendar/setup.rs calendar/ui.rs
            server_settings.rs server_settings/phone.rs server_settings/vault.rs server_settings/vault/probe.rs settings.rs wifi_picker.rs weather.rs fonts/clock-digits.ttf "${transcript_font}"
    VERBATIM
)
add_custom_target(mosaic_rust_build DEPENDS "${rust_lib}")
add_prebuilt_library(mosaic_rust "${rust_lib}" PRIV_REQUIRES mosaico_module_camera mosaico_nand_storage espressif__esp_new_jpeg lvgl__lvgl)
add_dependencies(${COMPONENT_LIB} mosaic_rust_build)
# Resolve native compiler helpers with ESP-IDF's RISC-V ABI before the Rust archive.
target_link_libraries(${COMPONENT_LIB} PRIVATE "-Wl,-lgcc" mosaic_rust)
