# This file is part of Shingo, a native Signal client.
#
# The Signal service layer is a Rust workspace in core/, built by cargo into
# libshingocore.so. It is a shared library so that the BoringSSL inside it
# stays private and can't clash with the OpenSSL that Qt and lib_base use.

function(add_shingo_core target_name)
    set(core_loc ${CMAKE_SOURCE_DIR}/core)
    set(cargo_target_dir ${CMAKE_BINARY_DIR}/cargo)
    if (CMAKE_BUILD_TYPE STREQUAL "Debug")
        set(cargo_profile dev)
        set(cargo_output debug)
    else()
        set(cargo_profile release)
        set(cargo_output release)
    endif()
    set(built_library ${cargo_target_dir}/${cargo_output}/libshingocore.so)
    set(library ${CMAKE_BINARY_DIR}/libshingocore.so)

    # Always runs, cargo decides itself whether anything changed.
    add_custom_target(shingo_core_cargo
        COMMAND cargo build
            --profile ${cargo_profile}
            --manifest-path ${core_loc}/Cargo.toml
            --target-dir ${cargo_target_dir}
            --package shingo-ffi
        COMMAND ${CMAKE_COMMAND} -E copy_if_different ${built_library} ${library}
        BYPRODUCTS ${library}
        WORKING_DIRECTORY ${core_loc}
        USES_TERMINAL
        COMMENT "Building Rust core"
    )

    add_library(shingo_core SHARED IMPORTED GLOBAL)
    set_target_properties(shingo_core PROPERTIES IMPORTED_LOCATION ${library})
    add_dependencies(${target_name} shingo_core_cargo)
    target_link_libraries(${target_name} PRIVATE shingo_core)
    set_target_properties(${target_name} PROPERTIES
        BUILD_RPATH "$ORIGIN"
        INSTALL_RPATH "$ORIGIN/../lib/shingo"
    )
endfunction()
