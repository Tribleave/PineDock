# SPDX-License-Identifier: MIT
cmake_minimum_required(VERSION 3.22)
project(pinedock_kio_test LANGUAGES CXX)
find_package(KF6KIO REQUIRED)
add_executable(kio-recycle kio-recycle.cpp)
set_target_properties(kio-recycle PROPERTIES POSITION_INDEPENDENT_CODE ON)
target_link_libraries(kio-recycle PRIVATE KF6::KIOCore)
