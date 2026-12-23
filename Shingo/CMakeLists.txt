# This file is part of Shingo, a native Signal client.

add_executable(Shingo WIN32 MACOSX_BUNDLE)
init_non_host_target(Shingo)

add_subdirectory(lib_rpl)
add_subdirectory(lib_crl)
add_subdirectory(lib_base)
add_subdirectory(lib_ui)
add_subdirectory(lib_qr)
add_subdirectory(codegen)
include(cmake/lib_spellcheck.cmake)

get_filename_component(src_loc SourceFiles REALPATH)
get_filename_component(res_loc Resources REALPATH)

include(${submodules_loc}/lib_ui/cmake/generate_styles.cmake)
include(cmake/generate_emoji_sprites.cmake)
include(cmake/shingo_core.cmake)
include(cmake/shingo_calls.cmake)

set(style_files
    calls/calls.style
    chat_helpers/chat_helpers.style
    contacts/contacts.style
    dialogs/dialogs.style
    editor/editor.style
    export/export.style
    history/history.style
    info/info.style
    media/media.style
    window/window.style
    shingo.style
)

generate_styles(Shingo ${src_loc} "${style_files}" ${submodules_loc}/lib_ui/ui/colors.palette)
generate_emoji_sprites(Shingo)
add_shingo_core(Shingo)
add_shingo_calls(Shingo)

target_precompile_headers(Shingo PRIVATE $<$<COMPILE_LANGUAGE:CXX>:${src_loc}/shingo_pch.h>)
nice_target_sources(Shingo ${src_loc}
PRIVATE
    ${style_files}

    calls/calls_api.h
    calls/calls_box.cpp
    calls/calls_box.h
    calls/calls_button.cpp
    calls/calls_button.h
    calls/calls_call.cpp
    calls/calls_call.h
    calls/calls_device_menu.cpp
    calls/calls_device_menu.h
    calls/calls_devices.cpp
    calls/calls_devices.h
    calls/calls_fake_peer.cpp
    calls/calls_fake_peer.h
    calls/calls_group_call.cpp
    calls/calls_group_call.h
    calls/calls_group_panel.cpp
    calls/calls_group_panel.h
    calls/calls_instance.cpp
    calls/calls_instance.h
    calls/calls_instance_group.cpp
    calls/calls_instance_link.cpp
    calls/calls_link_box.cpp
    calls/calls_link_box.h
    calls/calls_media.cpp
    calls/calls_media.h
    calls/calls_panel.cpp
    calls/calls_panel.h
    calls/calls_top_bar.cpp
    calls/calls_top_bar.h
    chat_helpers/dictionaries_box.cpp
    chat_helpers/dictionaries_box.h
    chat_helpers/emoji_list.cpp
    chat_helpers/emoji_list.h
    chat_helpers/emoji_panel.cpp
    chat_helpers/emoji_panel.h
    chat_helpers/spelling.cpp
    chat_helpers/spelling.h
    contacts/contacts_box.cpp
    contacts/contacts_box.h
    contacts/contacts_list.cpp
    contacts/contacts_list.h
    contacts/new_group_box.cpp
    contacts/new_group_box.h
    core/core_api.h
    core/core_service.cpp
    core/core_service.h
    core/flavor.h
    core/integrations.cpp
    core/integrations.h
    core/sandbox.cpp
    core/sandbox.h
    core/settings.cpp
    core/settings.h
    core/single_instance.cpp
    core/single_instance.h
    data/data_session.cpp
    data/data_session.h
    data/data_text.cpp
    data/data_text.h
    data/data_types.h
    data/data_typing.cpp
    data/data_typing.h
    dialogs/dialogs_list.cpp
    dialogs/dialogs_list.h
    dialogs/dialogs_notice.cpp
    dialogs/dialogs_notice.h
    dialogs/dialogs_widget.cpp
    dialogs/dialogs_widget.h
    editor/photo_editor.cpp
    editor/photo_editor.h
    export/export_box.cpp
    export/export_box.h
    history/history_chat_actions.cpp
    history/history_chat_actions.h
    history/history_choose_theme.cpp
    history/history_choose_theme.h
    history/history_contact_box.cpp
    history/history_contact_box.h
    history/history_edit_history_box.cpp
    history/history_edit_history_box.h
    history/history_forward_box.cpp
    history/history_forward_box.h
    history/history_list.cpp
    history/history_list.h
    history/history_jump_down.cpp
    history/history_jump_down.h
    history/history_mentions.cpp
    history/history_mentions.h
    history/history_pinned_bar.cpp
    history/history_pinned_bar.h
    history/history_poll_box.cpp
    history/history_poll_box.h
    history/history_reactions.cpp
    history/history_reactions.h
    history/history_seen_action.cpp
    history/history_seen_action.h
    history/history_send_files_box.cpp
    history/history_send_files_box.h
    history/history_voice_record.cpp
    history/history_voice_record.h
    history/history_widget.cpp
    history/history_widget.h
    info/info_common_groups.cpp
    info/info_common_groups.h
    info/info_edit_group_box.cpp
    info/info_edit_group_box.h
    info/info_group_link_box.cpp
    info/info_group_link_box.h
    info/info_media.cpp
    info/info_media.h
    info/info_my_profile.cpp
    info/info_my_profile.h
    info/info_nickname_box.cpp
    info/info_nickname_box.h
    info/info_panel.cpp
    info/info_panel.h
    info/info_peer_list.cpp
    info/info_peer_list.h
    info/info_labeled_row.cpp
    info/info_labeled_row.h
    info/info_load_when_seen.cpp
    info/info_load_when_seen.h
    info/info_profile.cpp
    info/info_profile.h
    info/info_safety_box.cpp
    info/info_safety_box.h
    intro/intro_link.cpp
    intro/intro_link.h
    intro/intro_transfer.cpp
    intro/intro_transfer.h
    media/media_files.cpp
    media/media_files.h
    media/media_gif.cpp
    media/media_gif.h
    media/media_player.cpp
    media/media_player.h
    media/media_prepare.cpp
    media/media_prepare.h
    media/media_probe.cpp
    media/media_probe.h
    media/media_viewer.cpp
    media/media_viewer.h
    media/media_voice_recorder.cpp
    media/media_voice_recorder.h
    ui/blurhash.cpp
    ui/blurhash.h
    ui/button_icon.cpp
    ui/button_icon.h
    ui/format.cpp
    ui/format.h
    ui/grouped_layout.cpp
    ui/grouped_layout.h
    ui/logo.cpp
    ui/logo.h
    ui/masked_image.cpp
    ui/masked_image.h
    ui/mute_menu.cpp
    ui/mute_menu.h
    ui/timer_menu.cpp
    ui/timer_menu.h
    ui/typing_dots.cpp
    ui/typing_dots.h
    ui/userpic.cpp
    ui/userpic.h
    ui/pill_button.cpp
    ui/pill_button.h
    ui/widgets/continuous_sliders.cpp
    ui/widgets/continuous_sliders.h
    ui/widgets/discrete_sliders.cpp
    ui/widgets/discrete_sliders.h
    window/main_window.cpp
    window/main_window.h
    window/session_widget.cpp
    window/session_widget.h
    window/window_chat.cpp
    window/window_chat.h
    window/window_chat_columns.cpp
    window/window_chat_columns.h
    window/window_appearance.cpp
    window/window_appearance.h
    window/window_chat_theme.cpp
    window/window_chat_theme.h
    window/window_captcha.cpp
    window/window_captcha.h
    window/window_launcher.cpp
    window/window_launcher.h
    window/window_main_menu.cpp
    window/window_main_menu.h
    window/window_notifications.cpp
    window/window_notifications.h
    window/window_settings_box.cpp
    window/window_settings_box.h
    window/window_theme.cpp
    window/window_theme.h
    window/window_title.cpp
    window/window_title.h
    window/window_tray.cpp
    window/window_tray.h
    window/window_wallpaper.cpp
    window/window_wallpaper.h
    window/window_wallpaper_box.cpp
    window/window_wallpaper_box.h
    main.cpp
    shingo_pch.h
)

nice_target_sources(Shingo ${res_loc}
PRIVATE
    shingo.qrc
)

target_include_directories(Shingo PRIVATE ${src_loc})

# Builds are Shingo Nightly, with data of their own, unless they're a
# release (scripts/release.sh). Their version says so, never the same as
# a release's.
option(SHINGO_RELEASE "Build Shingo itself rather than Shingo Nightly" OFF)
if (SHINGO_RELEASE)
    target_compile_definitions(Shingo PRIVATE SHINGO_RELEASE)
    target_compile_definitions(Shingo PRIVATE SHINGO_VERSION="${PROJECT_VERSION}")
else()
    target_compile_definitions(Shingo PRIVATE SHINGO_VERSION="${PROJECT_VERSION}-dev")
endif()

# Recording voice messages, call sounds, the camera and the screen.
find_package(Qt6 COMPONENTS Multimedia REQUIRED)

target_link_libraries(Shingo
PRIVATE
    Qt6::Multimedia
    desktop-app::lib_base
    desktop-app::lib_crl
    desktop-app::lib_ui
    desktop-app::lib_qr
    desktop-app::lib_spellcheck
    desktop-app::external_qt
    desktop-app::external_qt_static_plugins
)

set_target_properties(Shingo PROPERTIES
    AUTOMOC ON
    OUTPUT_NAME shingo
    RUNTIME_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}
)

target_prepare_qrc(Shingo)
