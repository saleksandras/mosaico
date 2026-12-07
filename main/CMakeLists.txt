idf_component_register(SRCS "board.c" "dashboard_platform.c" "wifi_picker.c" "wifi_station.c"
    PRIV_REQUIRES esp-mosaico-bsp mosaico_module_camera mosaico_nand_storage espressif__esp_new_jpeg
                  esp_wifi esp_netif esp_event nvs_flash esp_http_client tcp_transport mbedtls esp_timer)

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
            angle_game.rs angle_screen.rs breathing.rs breathing_recording.rs breathing_page.html breathing_screen.rs camera.rs camera_screen.rs photo_store.rs photo_jpeg.rs dashboard.rs face.rs motion.rs voice.rs whisper.rs
            flights/mod.rs flights/settings.rs flights/ui.rs flights/api.rs flights/alerts.rs flights/routes.rs device.rs pairing.rs
            calendar/mod.rs calendar/ical.rs calendar/recurrence.rs calendar/setup.rs calendar/ui.rs
            server_settings.rs settings.rs wifi_picker.rs weather.rs fonts/clock-digits.ttf "${transcript_font}"
    VERBATIM
)
add_custom_target(mosaic_rust_build DEPENDS "${rust_lib}")
add_prebuilt_library(mosaic_rust "${rust_lib}" PRIV_REQUIRES mosaico_module_camera mosaico_nand_storage espressif__esp_new_jpeg lvgl__lvgl)
add_dependencies(${COMPONENT_LIB} mosaic_rust_build)
# Resolve native compiler helpers with ESP-IDF's RISC-V ABI before the Rust archive.
target_link_libraries(${COMPONENT_LIB} PRIVATE "-Wl,-lgcc" mosaic_rust)
