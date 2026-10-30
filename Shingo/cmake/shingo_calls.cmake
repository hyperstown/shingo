# This file is part of Shingo, a native Signal client.
#
# Calls run in a Rust library of their own in calls/: Signal's RingRTC with
# its prebuilt WebRTC, built by cargo into libshingocalls.so. It is apart
# from the core because WebRTC carries a BoringSSL of its own, which must
# not meet libsignal's or the system OpenSSL; inside a cdylib it stays
# local.

function(add_shingo_calls target_name)
    set(calls_loc ${CMAKE_SOURCE_DIR}/calls)
    set(cargo_target_dir ${CMAKE_BINARY_DIR}/calls-cargo)
    if (CMAKE_BUILD_TYPE STREQUAL "Debug")
        set(cargo_profile dev)
        set(cargo_output debug)
    else()
        set(cargo_profile release)
        set(cargo_output release)
    endif()
    set(built_library ${cargo_target_dir}/${cargo_output}/libshingocalls.so)
    set(library ${CMAKE_BINARY_DIR}/libshingocalls.so)

    # Always runs, cargo decides itself whether anything changed.
    add_custom_target(shingo_calls_cargo
        COMMAND cargo build
            --profile ${cargo_profile}
            --manifest-path ${calls_loc}/Cargo.toml
            --target-dir ${cargo_target_dir}
        COMMAND ${CMAKE_COMMAND} -E copy_if_different ${built_library} ${library}
        BYPRODUCTS ${library}
        WORKING_DIRECTORY ${calls_loc}
        USES_TERMINAL
        COMMENT "Building calls"
    )

    add_library(shingo_calls SHARED IMPORTED GLOBAL)
    set_target_properties(shingo_calls PROPERTIES IMPORTED_LOCATION ${library})
    add_dependencies(${target_name} shingo_calls_cargo)
    target_link_libraries(${target_name} PRIVATE shingo_calls)
endfunction()
