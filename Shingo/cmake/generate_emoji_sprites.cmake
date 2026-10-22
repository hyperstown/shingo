# This file is part of Shingo, a native Signal client.
#
# lib_ui draws emoji from sprite sheets. Telegram ships Apple's artwork,
# we render ours from Noto Color Emoji at build time instead.

# codegen_emoji puts 32 * 16 emoji in one sprite, lib_ui computes how many
# sprites to load from the same emoji list. If an emoji update changes the
# count, render_emoji_sprites.cmake fails the build and this needs a bump.
set(emoji_sprites_count 8)

function(generate_emoji_sprites target_name)
    find_file(emoji_font NotoColorEmoji.ttf
        PATHS /usr/share/fonts/noto
        REQUIRED
        NO_DEFAULT_PATH
    )
    set(gen_dst ${CMAKE_CURRENT_BINARY_DIR}/gen/emoji)
    set(sprites "")
    foreach (index RANGE 1 ${emoji_sprites_count})
        list(APPEND sprites ${gen_dst}/emoji_${index}.webp)
    endforeach()

    set(lib_ui_loc ${submodules_loc}/lib_ui)
    add_custom_command(
    OUTPUT
        ${sprites}
    COMMAND
        ${CMAKE_COMMAND}
        -D codegen=$<TARGET_FILE:codegen_emoji>
        -D font=${emoji_font}
        -D output=${gen_dst}
        -D count=${emoji_sprites_count}
        -D emoji_map=${lib_ui_loc}/emoji.txt
        -D suggestions=${lib_ui_loc}/emoji_suggestions/emoji_autocomplete.json
        -P ${CMAKE_CURRENT_FUNCTION_LIST_DIR}/render_emoji_sprites.cmake
    COMMENT "Rendering emoji sprites (${target_name})"
    DEPENDS
        codegen_emoji
        ${emoji_font}
        ${lib_ui_loc}/emoji.txt
        ${CMAKE_CURRENT_FUNCTION_LIST_DIR}/render_emoji_sprites.cmake
    )

    qt_add_resources(${target_name} emoji_sprites
        PREFIX /gui/emoji
        BASE ${gen_dst}
        BIG_RESOURCES
        FILES ${sprites}
    )
endfunction()
