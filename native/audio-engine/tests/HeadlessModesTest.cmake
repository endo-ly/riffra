# Exercises the non-GUI modes with DISPLAY unset.
#
# Usage:
#   cmake -DENGINE=<riffra-engine> -DBUNDLE=<test vst3>
#         -DDESTINATION=<wave path> -P HeadlessModesTest.cmake

foreach(required ENGINE BUNDLE DESTINATION)
  if(NOT DEFINED ${required})
    message(FATAL_ERROR "${required} is required")
  endif()
endforeach()

file(TO_CMAKE_PATH "${ENGINE}" ENGINE)
file(TO_CMAKE_PATH "${BUNDLE}" BUNDLE)
file(TO_CMAKE_PATH "${DESTINATION}" DESTINATION)
unset(ENV{DISPLAY})

execute_process(
  COMMAND "${ENGINE}" --probe
  OUTPUT_VARIABLE probe_stdout
  ERROR_VARIABLE probe_stderr
  RESULT_VARIABLE probe_result
)
if(NOT probe_result EQUAL 0)
  message(FATAL_ERROR
    "riffra-engine --probe failed without DISPLAY (${probe_result})\nstdout:\n${probe_stdout}\nstderr:\n${probe_stderr}")
endif()
string(STRIP "${probe_stdout}" probe_stdout)
string(JSON probe_type ERROR_VARIABLE probe_json_error GET "${probe_stdout}" type)
if(probe_json_error OR NOT probe_type STREQUAL "audioDeviceProbe")
  message(FATAL_ERROR
    "riffra-engine --probe returned an invalid response (${probe_json_error}):\n${probe_stdout}")
endif()

execute_process(
  COMMAND "${ENGINE}" --scan "${BUNDLE}"
  OUTPUT_VARIABLE scan_stdout
  ERROR_VARIABLE scan_stderr
  RESULT_VARIABLE scan_result
)
if(NOT scan_result EQUAL 0)
  message(FATAL_ERROR
    "riffra-engine --scan failed without DISPLAY (${scan_result})\nstdout:\n${scan_stdout}\nstderr:\n${scan_stderr}")
endif()
string(STRIP "${scan_stdout}" scan_stdout)
string(JSON scan_type ERROR_VARIABLE scan_json_error GET "${scan_stdout}" type)
if(scan_json_error OR NOT scan_type STREQUAL "pluginScanResult")
  message(FATAL_ERROR
    "riffra-engine --scan returned an invalid response (${scan_json_error}):\n${scan_stdout}")
endif()

set(ENV{RIFFRA_TEST_PLUGIN_STDOUT} "1")
execute_process(
  COMMAND "${CMAKE_COMMAND}"
    "-DENGINE=${ENGINE}"
    "-DBUNDLE=${BUNDLE}"
    "-DDESTINATION=${DESTINATION}"
    -P "${CMAKE_CURRENT_LIST_DIR}/render/RenderProtocolIsolationTest.cmake"
  RESULT_VARIABLE render_result
)
if(NOT render_result EQUAL 0)
  message(FATAL_ERROR "riffra-engine --render failed without DISPLAY")
endif()
