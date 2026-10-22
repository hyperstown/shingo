# This file is part of Shingo, a native Signal client.
#
# Script mode helper for generate_emoji_sprites().

file(MAKE_DIRECTORY ${output})
execute_process(
    COMMAND ${CMAKE_COMMAND} -E env QT_QPA_PLATFORM=offscreen
        ${codegen} -o${output} --images ${font} ${emoji_map} ${suggestions}
    COMMAND_ERROR_IS_FATAL ANY
)
math(EXPR next "${count} + 1")
if (NOT EXISTS ${output}/emoji_${count}.webp OR EXISTS ${output}/emoji_${next}.webp)
    message(FATAL_ERROR "Emoji sprite count changed, update emoji_sprites_count.")
endif()
