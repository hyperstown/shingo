# This file is part of Shingo, a native Signal client.
#
# Telegram's spellchecker with bundled Hunspell, without what we don't use
# and its own CMakeLists.txt would bring: syntax highlighting of code
# (lib_prisma), language recognition (cld3) and system spellcheckers.

add_library(lib_spellcheck STATIC)
add_library(desktop-app::lib_spellcheck ALIAS lib_spellcheck)
init_target(lib_spellcheck)

set(spellcheck_loc ${submodules_loc}/lib_spellcheck)

target_precompile_headers(lib_spellcheck PRIVATE
    ${spellcheck_loc}/spellcheck/spellcheck_pch.h)
nice_target_sources(lib_spellcheck ${spellcheck_loc}
PRIVATE
    spellcheck/platform/platform_spellcheck.h
    spellcheck/platform/platform_spellcheck_async.cpp
    spellcheck/third_party/hunspell_controller.cpp
    spellcheck/third_party/hunspell_controller.h
    spellcheck/third_party/spellcheck_hunspell.cpp
    spellcheck/third_party/spellcheck_hunspell.h
    spellcheck/spellcheck_types.h
    spellcheck/spellcheck_utils.cpp
    spellcheck/spellcheck_utils.h
    spellcheck/spellcheck_value.cpp
    spellcheck/spellcheck_value.h
    spellcheck/spelling_highlighter.cpp
    spellcheck/spelling_highlighter.h
    spellcheck/spelling_highlighter_helper.cpp
    spellcheck/spelling_highlighter_helper.h
)

target_compile_definitions(lib_spellcheck PRIVATE SPELLCHECK_HAVE_HUNSPELL)

target_include_directories(lib_spellcheck
PUBLIC
    ${spellcheck_loc}
)

target_link_libraries(lib_spellcheck
PRIVATE
    desktop-app::lib_ui
    desktop-app::lib_base
    desktop-app::lib_rpl
    desktop-app::lib_crl
    desktop-app::external_qt
    desktop-app::external_ranges
    desktop-app::external_gsl
    desktop-app::external_xxhash
    desktop-app::external_hunspell
)
