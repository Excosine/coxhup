cmake_minimum_required(VERSION 3.15)
project(rime-coxhup LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# Private librime headers and link target. For a local librime source tree:
#   -DRIME_INCLUDE_DIR=D:/code/coxhup/upstream/rime-librime/src
#   -DRIME_LIBRARY=<path to rime.lib / librime.so / rime.dll import lib>
# For a Windows build that statically links librime into Weasel, RIME_LIBRARY
# can point at that library; see README.md.
set(RIME_INCLUDE_DIR "" CACHE PATH "librime private include directory (contains rime/ and rime_api.h)")
set(RIME_LIBRARY "" CACHE FILEPATH "librime library or import library")
set(COXHUP_LIBRARY "" CACHE FILEPATH "Rust coxhup cdylib import library / shared library")
set(COXHUP_INCLUDE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/include" CACHE PATH "coxhup C ABI header directory")

if(NOT RIME_INCLUDE_DIR OR NOT RIME_LIBRARY OR NOT COXHUP_LIBRARY)
  message(FATAL_ERROR
    "Set RIME_INCLUDE_DIR, RIME_LIBRARY and COXHUP_LIBRARY. "
    "See rime-coxhup/README.md for the planned Weasel/librime build steps.")
endif()

add_library(rime-coxhup MODULE
  src/coxhup_translator.cc
)
target_include_directories(rime-coxhup PRIVATE
  "${RIME_INCLUDE_DIR}"
  "${COXHUP_INCLUDE_DIR}"
)
target_link_libraries(rime-coxhup PRIVATE
  "${RIME_LIBRARY}"
  "${COXHUP_LIBRARY}"
)
set_target_properties(rime-coxhup PROPERTIES
  OUTPUT_NAME "rime-coxhup"
)
