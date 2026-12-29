cmake_minimum_required(VERSION 3.16)
project(davis_check LANGUAGES CXX)

find_package(Geant4 REQUIRED)
include(${Geant4_USE_FILE})

add_executable(davis_check davis_check.cc)
target_link_libraries(davis_check ${Geant4_LIBRARIES})
