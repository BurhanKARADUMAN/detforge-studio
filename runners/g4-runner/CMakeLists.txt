cmake_minimum_required(VERSION 3.16)
project(df_g4_runner LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(Geant4 REQUIRED)
include(${Geant4_USE_FILE})

add_executable(df-g4-runner src/main.cpp)
target_link_libraries(df-g4-runner PRIVATE ${Geant4_LIBRARIES})

# regression benchmark h (broad-beam build-up); not used by the product pipeline.
add_executable(df-g4-bench-buildup src/bench_buildup.cpp)
target_link_libraries(df-g4-bench-buildup PRIVATE ${Geant4_LIBRARIES})
# regression benchmark n (Highland theta_0 vs Geant4 muon transport); not used by the product pipeline.
add_executable(df-g4-bench-mcs src/bench_mcs.cpp)
target_link_libraries(df-g4-bench-mcs PRIVATE ${Geant4_LIBRARIES})