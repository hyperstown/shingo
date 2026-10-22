# This file is part of Shingo, a native Signal client.
#
# The build layout mirrors Telegram Desktop's, so that the desktop-app
# libraries (lib_ui, lib_base, ...) and cmake_helpers work unmodified.

cmake_minimum_required(VERSION 3.25...3.31)

set_property(GLOBAL PROPERTY USE_FOLDERS ON)

include(cmake/validate_special_target.cmake)

project(Shingo
    LANGUAGES C CXX
    VERSION 0.1.0
    DESCRIPTION "Native Signal client"
)

get_filename_component(third_party_loc "Shingo/ThirdParty" REALPATH)
get_filename_component(submodules_loc "Shingo" REALPATH)
get_filename_component(cmake_helpers_loc "cmake" REALPATH)

# System Qt already brings its own input method plugins.
set(DESKTOP_APP_DISABLE_QT_PLUGINS ON)

include(cmake/variables.cmake)
include(cmake/nice_target_sources.cmake)
include(cmake/target_compile_options_if_exists.cmake)
include(cmake/target_link_frameworks.cmake)
include(cmake/target_link_options_if_exists.cmake)
include(cmake/init_target.cmake)
include(cmake/generate_target.cmake)
include(cmake/target_prepare_qrc.cmake)

include(cmake/options.cmake)
include(cmake/external/qt/package.cmake)

# Telegram-only dependencies that lib_ui and lib_base don't need.
set(desktop_app_skip_libs
    ada
    angle
    auto_updates
    boost
    cld3
    cmark_gfm
    dispatch
    ffmpeg
    glibmm
    hunspell
    iconv
    microtex
    minizip
    openal
    openh264
    opus
    rlottie
    rnnoise
    tde2e
    ton
    variant
    vpx
    webrtc
)

add_subdirectory(cmake)
add_subdirectory(Shingo)
