idf_component_register(SRCS "board.c" "dashboard_platform.c" "wifi_picker.c" "wifi_station.c"
    PRIV_REQUIRES esp-mosaico-bsp esp_wifi esp_netif esp_event nvs_flash esp_http_client mbedtls esp_timer)

find_program(CARGO cargo REQUIRED)
set(rust_target riscv32imafc-unknown-none-elf)
set(cargo_dir "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(rust_lib "${cargo_dir}/${rust_target}/release/libmosaic.a")
add_custom_command(
    OUTPUT "${rust_lib}"
    COMMAND "${CARGO}" build --release --locked --target "${rust_target}"
            --target-dir "${cargo_dir}" --manifest-path "${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml"
    DEPENDS Cargo.toml Cargo.lock demo.rs ai_button.rs dashboard.rs face.rs weather.rs fonts/clock-digits.ttf
    VERBATIM
)
add_custom_target(mosaic_rust_build DEPENDS "${rust_lib}")
add_prebuilt_library(mosaic_rust "${rust_lib}")
add_dependencies(${COMPONENT_LIB} mosaic_rust_build)
target_link_libraries(${COMPONENT_LIB} PRIVATE mosaic_rust)
