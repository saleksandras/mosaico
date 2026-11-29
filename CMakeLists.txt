cmake_minimum_required(VERSION 3.22)

# Keep the whole checkout because the BSP references a sibling NAND component.
include(FetchContent)
FetchContent_Declare(mosaico_bsp
    GIT_REPOSITORY https://github.com/esp-mosaico/esp-mosaico-bsp.git
    GIT_TAG d1eef04db4c96f027891cdb05aa6c1c5f2cbc5e8
)
FetchContent_MakeAvailable(mosaico_bsp)
set(EXTRA_COMPONENT_DIRS
    "${mosaico_bsp_SOURCE_DIR}/components/esp-mosaico-bsp"
    "${mosaico_bsp_SOURCE_DIR}/components/mosaico_module_camera"
    "${mosaico_bsp_SOURCE_DIR}/components/mosaico_nand_storage")

include($ENV{IDF_PATH}/tools/cmake/project.cmake)
project(mosaic_hello)
