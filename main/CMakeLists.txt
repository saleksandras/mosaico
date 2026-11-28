idf_component_register(SRCS "board.c" PRIV_REQUIRES esp-mosaico-bsp)

find_program(RUSTC rustc REQUIRED)
set(demo_source "${CMAKE_CURRENT_SOURCE_DIR}/demo.rs")
set(demo_object "${CMAKE_CURRENT_BINARY_DIR}/demo.o")
add_custom_command(
    OUTPUT "${demo_object}"
    COMMAND "${RUSTC}" --edition=2024 --crate-type=lib --emit=obj
            --target riscv32imafc-unknown-none-elf -C opt-level=s -C panic=abort
            -o "${demo_object}" "${demo_source}"
    DEPENDS "${demo_source}"
    VERBATIM
)
set_source_files_properties("${demo_object}" PROPERTIES GENERATED TRUE EXTERNAL_OBJECT TRUE)
target_sources(${COMPONENT_LIB} PRIVATE "${demo_object}")
