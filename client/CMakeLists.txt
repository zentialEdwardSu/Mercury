cmake_minimum_required(VERSION 3.24)
project(mercury_windows LANGUAGES C CXX)

if(NOT MSVC OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "Mercury requires the Visual Studio x64 toolchain")
endif()

# Cargo resolves the SDK revision. Build its DLL and regression tests in one graph.
set(PEER_SDK "" CACHE PATH "Cargo checkout of peer-connection")
if(NOT EXISTS "${PEER_SDK}/native/windows/CMakeLists.txt")
    message(FATAL_ERROR "Pass -DPEER_SDK=<peer-connection checkout>")
endif()
include(CTest)
add_subdirectory("${PEER_SDK}/native/windows" peer-windows)
install(TARGETS peer_connection_windows RUNTIME DESTINATION .)

# The Rust executable links to the dynamic MSVC runtime.
set(CMAKE_INSTALL_SYSTEM_RUNTIME_LIBS_SKIP TRUE)
include(InstallRequiredSystemLibraries)
list(FILTER CMAKE_INSTALL_SYSTEM_RUNTIME_LIBS INCLUDE REGEX "/vcruntime140\\.dll$")
if(NOT CMAKE_INSTALL_SYSTEM_RUNTIME_LIBS)
    message(FATAL_ERROR "Visual C++ x64 redistributable not found")
endif()
install(FILES ${CMAKE_INSTALL_SYSTEM_RUNTIME_LIBS} Install.ps1 README.md DESTINATION .)
