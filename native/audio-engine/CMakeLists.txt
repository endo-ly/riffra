cmake_minimum_required(VERSION 3.22)

if(POLICY CMP0141)
  cmake_policy(SET CMP0141 NEW)
  set(CMAKE_POLICY_DEFAULT_CMP0141 NEW CACHE STRING "" FORCE)
endif()
if(NOT DEFINED CMAKE_MSVC_DEBUG_INFORMATION_FORMAT)
  set(CMAKE_MSVC_DEBUG_INFORMATION_FORMAT
    "$<$<CONFIG:Debug,RelWithDebInfo>:Embedded>" CACHE STRING "" FORCE)
endif()

project(riffra_audio VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

include(FetchContent)
include(CTest)

set(RIFFRA_SANITIZER "" CACHE STRING "Sanitizer applied to every target: thread, address, or empty.")
set_property(CACHE RIFFRA_SANITIZER PROPERTY STRINGS "" thread address)
if(RIFFRA_SANITIZER)
  if(MSVC OR NOT RIFFRA_SANITIZER MATCHES "^(thread|address)$")
    message(FATAL_ERROR "RIFFRA_SANITIZER supports thread or address with Clang or GCC.")
  endif()
  add_compile_options(-fsanitize=${RIFFRA_SANITIZER} -fno-omit-frame-pointer)
  add_link_options(-fsanitize=${RIFFRA_SANITIZER})
endif()

option(RIFFRA_BUILTIN_RESOURCE_STAGE_ONLY
  "Configure only the built-in resource staging target." OFF)

set(RIFFRA_SONALLOY_VERSION "2026.12.12")
set(RIFFRA_SONALLOY_SOURCE_RELEASE "v${RIFFRA_SONALLOY_VERSION}")

FetchContent_Declare(
  SONALLOY
  GIT_REPOSITORY https://github.com/endo-ly/sonalloy.git
  GIT_TAG "${RIFFRA_SONALLOY_SOURCE_RELEASE}"
  GIT_SHALLOW TRUE
  GIT_PROGRESS TRUE
)
FetchContent_MakeAvailable(SONALLOY)

set(RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT
  "${CMAKE_CURRENT_BINARY_DIR}/riffra-resources")
set(RIFFRA_BUILTIN_RESOURCE_ROOT
  "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/instruments/builtin")
sonalloy_stage_builtin_bundle(
  TARGET riffra-builtin-resource-stage
  DESTINATION "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}"
)

if(RIFFRA_BUILTIN_RESOURCE_STAGE_ONLY)
  return()
endif()

FetchContent_Declare(
  JUCE
  GIT_REPOSITORY https://github.com/juce-framework/JUCE.git
  GIT_TAG 9.0.0
  GIT_SHALLOW TRUE
  GIT_PROGRESS TRUE
)
FetchContent_MakeAvailable(JUCE)

juce_add_console_app(riffra-audio
  PRODUCT_NAME "Riffra Audio Engine"
  COMPANY_NAME "Riffra"
  VERSION "${PROJECT_VERSION}"
)

juce_add_console_app(riffra-plugin-scan
  PRODUCT_NAME "Riffra Plugin Scanner"
  COMPANY_NAME "Riffra"
  VERSION "${PROJECT_VERSION}"
)

juce_add_console_app(riffra-render
  PRODUCT_NAME "Riffra Offline Renderer"
  COMPANY_NAME "Riffra"
  VERSION "${PROJECT_VERSION}"
)

add_custom_target(riffra-runtime-sidecars ALL
  DEPENDS riffra-audio riffra-plugin-scan riffra-render sonalloy::cli
)

# The distributed THIRD_PARTY_NOTICES.md joins the staged Sonalloy notices
# with the repository-root notices (Airwindows algorithms), so both ride in
# the one file the Tauri bundle and the headless resources ship.
set(RIFFRA_THIRD_PARTY_NOTICES
  "${CMAKE_CURRENT_BINARY_DIR}/riffra-third-party-notices/THIRD_PARTY_NOTICES.md")
add_custom_command(
  OUTPUT "${RIFFRA_THIRD_PARTY_NOTICES}"
  COMMAND "${CMAKE_COMMAND}"
          "-DSONALLOY_NOTICES=${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/THIRD_PARTY_NOTICES.md"
          "-DRIFFRA_NOTICES=${CMAKE_CURRENT_SOURCE_DIR}/../../THIRD_PARTY_NOTICES.md"
          "-DOUTPUT=${RIFFRA_THIRD_PARTY_NOTICES}"
          -P "${CMAKE_CURRENT_SOURCE_DIR}/cmake/merge-third-party-notices.cmake"
  DEPENDS "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/THIRD_PARTY_NOTICES.md"
          "${CMAKE_CURRENT_SOURCE_DIR}/../../THIRD_PARTY_NOTICES.md"
          "${CMAKE_CURRENT_SOURCE_DIR}/cmake/merge-third-party-notices.cmake"
  VERBATIM
)
add_custom_target(riffra-third-party-notices ALL
  DEPENDS "${RIFFRA_THIRD_PARTY_NOTICES}"
)
add_dependencies(riffra-third-party-notices riffra-builtin-resource-stage)
add_dependencies(riffra-runtime-sidecars riffra-third-party-notices)

add_library(riffra-engine-core STATIC)
add_library(riffra-serve-core STATIC)

target_sources(riffra-engine-core PRIVATE
  src/concurrency/BoundedMpmcQueue.h
  src/concurrency/CancellationToken.h
  src/concurrency/RealtimeCommandQueue.h
  src/concurrency/RetireQueue.h
  src/concurrency/SeqLockFrame.h
  src/contract/ContractReader.cpp
  src/contract/ContractReader.h
  src/contract/ExecutionGraph.h
  src/contract/ExecutionGraphDecoder.h
  src/contract/InstrumentPreview.h
  src/contract/LoadProgress.h
  src/contract/SidecarCommands.h
  src/contract/SidecarMessages.h
  src/contract/generated/ContractCodecSupport.gen.hpp
  src/contract/generated/ExecutionGraph.gen.cpp
  src/contract/generated/ExecutionGraph.gen.hpp
  src/contract/generated/SidecarProtocol.gen.cpp
  src/contract/generated/SidecarProtocol.gen.hpp
  src/protocol/AudioProtocol.cpp
  src/protocol/AudioProtocol.h
  src/protocol/CommandResponder.cpp
  src/protocol/CommandResponder.h
  src/protocol/OutputQueue.h
  src/protocol/ProtocolChannel.cpp
  src/protocol/ProtocolChannel.h
  src/automation/AutomationRuntime.h
  src/automation/MixAutomation.h
  src/effects/CompressorProcessor.cpp
  src/effects/CompressorProcessor.h
  src/effects/DelayProcessor.cpp
  src/effects/DelayProcessor.h
  src/effects/EqProcessor.cpp
  src/effects/EqProcessor.h
  src/effects/FilterProcessor.cpp
  src/effects/FilterProcessor.h
  src/effects/FlangerProcessor.cpp
  src/effects/FlangerProcessor.h
  src/effects/InternalDspPrimitives.h
  src/effects/InternalEffectCatalog.h
  src/effects/InternalEffectProcessor.h
  src/effects/InternalEffectRegistry.cpp
  src/effects/InternalEffectRegistry.h
  src/effects/InternalEffectRuntime.cpp
  src/effects/InternalEffectRuntime.h
  src/effects/PhaserProcessor.cpp
  src/effects/PhaserProcessor.h
  src/effects/TransientShaperProcessor.cpp
  src/effects/TransientShaperProcessor.h
  src/effects/UtilityProcessor.cpp
  src/effects/UtilityProcessor.h
  src/effects/airwindows/AirwindowsCommon.h
  src/effects/airwindows/AmbientReverbProcessor.cpp
  src/effects/airwindows/AmbientReverbProcessor.h
  src/effects/airwindows/BitcrusherProcessor.cpp
  src/effects/airwindows/BitcrusherProcessor.h
  src/effects/airwindows/CharacterCompressorProcessor.cpp
  src/effects/airwindows/CharacterCompressorProcessor.h
  src/effects/airwindows/ChorusProcessor.cpp
  src/effects/airwindows/ChorusProcessor.h
  src/effects/airwindows/ClipperProcessor.cpp
  src/effects/airwindows/ClipperProcessor.h
  src/effects/airwindows/DriveSaturatorProcessor.cpp
  src/effects/airwindows/DriveSaturatorProcessor.h
  src/effects/airwindows/PlateReverbProcessor.cpp
  src/effects/airwindows/PlateReverbProcessor.h
  src/effects/airwindows/TapeSaturatorProcessor.cpp
  src/effects/airwindows/TapeSaturatorProcessor.h
  src/effects/airwindows/WavefoldSaturatorProcessor.cpp
  src/effects/airwindows/WavefoldSaturatorProcessor.h
  src/plugins/FaultInjection.cpp
  src/plugins/FaultInjection.h
  src/plugins/CrashBreadcrumb.cpp
  src/plugins/CrashBreadcrumb.h
  src/plugins/EffectRuntime.h
  src/plugins/PluginChain.cpp
  src/plugins/PluginChain.h
  src/plugins/PluginEditorHost.cpp
  src/plugins/PluginEditorHost.h
  src/plugins/PluginRack.cpp
  src/plugins/PluginRack.h
  src/plugins/PluginRackState.cpp
  src/plugins/PluginThreadDispatch.cpp
  src/plugins/PluginThreadDispatch.h
  src/plugins/PluginTransportPosition.h
  src/instruments/InstrumentRuntime.h
  src/instruments/SonalloyInstrumentRuntime.cpp
  src/instruments/SonalloyInstrumentRuntime.h
  src/instruments/Vst3InstrumentRuntime.cpp
  src/instruments/Vst3InstrumentRuntime.h
  src/recording/ArrangeRecordingSession.cpp
  src/recording/ArrangeRecordingSession.h
  src/recording/ArrangementCaptureSink.h
  src/recording/RecordingCaptureRuntime.cpp
  src/recording/RecordingCaptureRuntime.h
  src/recording/RecordingSession.cpp
  src/recording/RecordingSession.h
  src/timeline/ArrangementGraph.cpp
  src/timeline/ArrangementGraph.h
  src/timeline/ControlGraphRegistry.cpp
  src/timeline/ControlGraphRegistry.h
  src/timeline/IdleSuspension.h
  src/timeline/MetronomeClicks.cpp
  src/timeline/MetronomeClicks.h
  src/timeline/MidiNoteTransform.h
  src/timeline/MidiScheduler.cpp
  src/timeline/MidiScheduler.h
  src/timeline/MidiSourceRegistry.cpp
  src/timeline/MidiSourceRegistry.h
  src/timeline/MixRouteDelay.h
  src/timeline/MixerRuntime.h
  src/timeline/PreparedTimeline.h
  src/timeline/RealtimeCommand.h
  src/timeline/RealtimeFrame.h
  src/timeline/TimelineEngine.cpp
  src/timeline/TimelineEngine.h
  src/timeline/TimelineEngineDevices.cpp
  src/timeline/TimelineEngineRecording.cpp
  src/timeline/TimelineEngineMidi.cpp
  src/timeline/TimelineEngineMix.cpp
  src/timeline/TimelineReadAheadSource.h
  src/timeline/TimelineSnapshotBuilder.cpp
  src/timeline/TimelineSnapshotBuilder.h
  src/timeline/TimelineTimebase.h
  src/timeline/TrackProcessingPool.cpp
  src/timeline/TrackProcessingPool.h
  src/timeline/TrackRuntime.h
  src/render/OfflineRenderer.cpp
  src/render/OfflineRenderer.h
  src/preview/InstrumentPreviewSession.cpp
  src/preview/InstrumentPreviewSession.h
  src/preview/PluginAudition.cpp
  src/preview/PluginAudition.h
  src/preview/PreviewEngine.cpp
  src/preview/PreviewEngine.h
  src/rig/RigEngine.cpp
  src/rig/RigEngine.h
)

target_sources(riffra-serve-core PRIVATE
  src/pipeline/AudioMetrics.cpp
  src/pipeline/AudioMetrics.h
  src/pipeline/AudioRenderPipeline.cpp
  src/pipeline/AudioRenderPipeline.h
  src/pipeline/AudioSafetyDsp.h
  src/pipeline/RecordingController.cpp
  src/pipeline/RecordingController.h
  src/device/AudioConfiguration.h
  src/device/AudioDeviceCallback.cpp
  src/device/AudioDeviceCallback.h
  src/device/AudioDeviceController.cpp
  src/device/AudioDeviceController.h
  src/device/AudioDeviceService.cpp
  src/device/AudioDeviceService.h
  src/device/MidiInputService.cpp
  src/device/MidiInputService.h
  src/app/AudioCommandDispatcher.cpp
  src/app/AudioCommandDispatcher.h
  src/app/AudioEngine.cpp
  src/app/AudioEngine.h
  src/app/AudioStatusBuilder.cpp
  src/app/AudioStatusBuilder.h
  src/app/RuntimeLifecycleExecutor.cpp
  src/app/RuntimeLifecycleExecutor.h
  src/app/commands/DeviceCommands.cpp
  src/app/commands/MidiCommands.cpp
  src/app/commands/PreviewCommands.cpp
  src/app/commands/RigCommands.cpp
  src/app/commands/RecordingCommands.cpp
  src/app/commands/TimelineCommands.cpp
  src/app/commands/TrackDeviceCommands.cpp
  src/app/commands/TrackMixCommands.cpp
)

target_sources(riffra-audio PRIVATE
  sidecars/audio/AudioMain.cpp
)

target_sources(riffra-plugin-scan PRIVATE
  sidecars/plugin-scan/PluginScanMain.cpp
  src/contract/SidecarMessages.h
  src/contract/generated/ContractCodecSupport.gen.hpp
  src/contract/generated/ExecutionGraph.gen.cpp
  src/contract/generated/ExecutionGraph.gen.hpp
  src/contract/generated/SidecarProtocol.gen.cpp
  src/contract/generated/SidecarProtocol.gen.hpp
  src/plugins/CrashBreadcrumb.cpp
  src/plugins/CrashBreadcrumb.h
  src/plugins/FaultInjection.cpp
  src/plugins/FaultInjection.h
  src/plugins/PluginRack.cpp
  src/plugins/PluginRack.h
  src/plugins/PluginRackState.cpp
  src/protocol/ProtocolChannel.cpp
  src/protocol/ProtocolChannel.h
)

target_sources(riffra-render PRIVATE
  sidecars/render/RenderMain.cpp
)

set(RIFFRA_AUDIO_PLATFORM_DEFINITIONS)
if(CMAKE_SYSTEM_NAME STREQUAL "Windows")
  list(APPEND RIFFRA_AUDIO_PLATFORM_DEFINITIONS JUCE_ASIO=1)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  list(APPEND RIFFRA_AUDIO_PLATFORM_DEFINITIONS
    JUCE_ALSA=1
    JUCE_JACK=0
  )
endif()

set(RIFFRA_COMMON_JUCE_DEFINITIONS
  JUCE_PLUGINHOST_VST3=1
  JUCE_PLUGINHOST_LADSPA=0
  JUCE_USE_CURL=0
  JUCE_WEB_BROWSER=0
)

set(RIFFRA_AUDIO_JUCE_DEFINITIONS
  ${RIFFRA_AUDIO_PLATFORM_DEFINITIONS}
  ${RIFFRA_COMMON_JUCE_DEFINITIONS}
)

set(RIFFRA_PLUGIN_SCAN_JUCE_DEFINITIONS
  ${RIFFRA_COMMON_JUCE_DEFINITIONS}
)

set(RIFFRA_RENDER_JUCE_DEFINITIONS
  ${RIFFRA_COMMON_JUCE_DEFINITIONS}
)

target_compile_definitions(riffra-engine-core PUBLIC
  ${RIFFRA_RENDER_JUCE_DEFINITIONS}
)

target_compile_definitions(riffra-serve-core PRIVATE
  ${RIFFRA_AUDIO_PLATFORM_DEFINITIONS}
)

target_compile_definitions(riffra-audio PRIVATE
  ${RIFFRA_AUDIO_JUCE_DEFINITIONS}
)

target_compile_definitions(riffra-plugin-scan PRIVATE
  ${RIFFRA_PLUGIN_SCAN_JUCE_DEFINITIONS}
)

set(RIFFRA_RENDER_JUCE_LIBRARIES
  juce::juce_audio_formats
  juce::juce_audio_processors
  juce::juce_core
  juce::juce_dsp
  juce::juce_events
  juce::juce_recommended_config_flags
  juce::juce_recommended_lto_flags
  juce::juce_recommended_warning_flags
)

set(RIFFRA_AUDIO_JUCE_LIBRARIES
  juce::juce_audio_devices
  juce::juce_recommended_config_flags
  juce::juce_recommended_lto_flags
  juce::juce_recommended_warning_flags
)

set(RIFFRA_PLUGIN_SCAN_JUCE_LIBRARIES
  juce::juce_audio_processors
  juce::juce_core
  juce::juce_events
  juce::juce_recommended_config_flags
  juce::juce_recommended_lto_flags
  juce::juce_recommended_warning_flags
)

target_link_libraries(riffra-engine-core PUBLIC
  ${RIFFRA_RENDER_JUCE_LIBRARIES}
  sonalloy::capi
)

if(MSVC)
  target_link_libraries(riffra-engine-core PUBLIC Synchronization)
endif()

target_link_libraries(riffra-serve-core PUBLIC
  riffra-engine-core
  ${RIFFRA_AUDIO_JUCE_LIBRARIES}
)

target_link_libraries(riffra-audio PRIVATE
  riffra-serve-core
)

target_link_libraries(riffra-plugin-scan PRIVATE
  ${RIFFRA_PLUGIN_SCAN_JUCE_LIBRARIES}
)

target_link_libraries(riffra-render PRIVATE
  riffra-engine-core
)

juce_generate_juce_header(riffra-audio)
juce_generate_juce_header(riffra-plugin-scan)
juce_generate_juce_header(riffra-render)

target_include_directories(riffra-engine-core PUBLIC
  ${CMAKE_CURRENT_SOURCE_DIR}/src
)

add_dependencies(riffra-engine-core riffra-builtin-resource-stage)

target_include_directories(riffra-plugin-scan PRIVATE
  ${CMAKE_CURRENT_SOURCE_DIR}/src
)

target_include_directories(riffra-serve-core PUBLIC
  ${CMAKE_CURRENT_SOURCE_DIR}/src
)

if(MSVC)
  set(RIFFRA_MSVC_WARNINGS /W4 /permissive- /EHsc /utf-8)
  foreach(target IN ITEMS
      riffra-engine-core
      riffra-serve-core
      riffra-audio
      riffra-plugin-scan
      riffra-render)
    target_compile_options(${target} PRIVATE ${RIFFRA_MSVC_WARNINGS})
  endforeach()
endif()

function(riffra_generate_core_juce_header core_target app_target)
  get_target_property(juce_defs_file ${app_target} JUCE_DEFS_FILE)
  set(juce_directory
    ${CMAKE_CURRENT_BINARY_DIR}/${core_target}_artefacts/JuceLibraryCode)
  set(juce_header ${juce_directory}/JuceHeader.h)
  set(header_target ${core_target}-juce-header)

  add_custom_command(
    OUTPUT ${juce_header}
    COMMAND ${CMAKE_COMMAND} -E make_directory ${juce_directory}
    COMMAND juce::juceaide header ${juce_defs_file} ${juce_header}
    DEPENDS ${juce_defs_file}
    VERBATIM
  )
  add_custom_target(${header_target} DEPENDS ${juce_header})
  add_dependencies(${core_target} ${header_target})
  target_sources(${core_target} PRIVATE ${juce_header})
  target_include_directories(${core_target} PUBLIC ${juce_directory})
endfunction()

riffra_generate_core_juce_header(riffra-engine-core riffra-render)
riffra_generate_core_juce_header(riffra-serve-core riffra-audio)

if(BUILD_TESTING)
  juce_add_plugin(riffra-test-effect
    COMPANY_NAME Riffra
    IS_SYNTH FALSE
    NEEDS_MIDI_INPUT FALSE
    NEEDS_MIDI_OUTPUT FALSE
    FORMATS VST3
    PLUGIN_MANUFACTURER_CODE Rifr
    PLUGIN_CODE Tste
    PRODUCT_NAME "Riffra Test Effect"
    NEEDS_WEB_BROWSER FALSE
    NEEDS_CURL FALSE)
  target_sources(riffra-test-effect PRIVATE
    tests/support/TestVstPlugin.cpp)
  target_compile_definitions(riffra-test-effect PRIVATE
    JUCE_VST3_CAN_REPLACE_VST2=0
    JUCE_USE_CURL=0
    JUCE_WEB_BROWSER=0)
  target_link_libraries(riffra-test-effect PRIVATE
    juce::juce_audio_utils
    juce::juce_recommended_config_flags
    juce::juce_recommended_lto_flags
    juce::juce_recommended_warning_flags)
  juce_add_plugin(riffra-test-instrument
    COMPANY_NAME Riffra
    IS_SYNTH TRUE
    NEEDS_MIDI_INPUT TRUE
    NEEDS_MIDI_OUTPUT FALSE
    FORMATS VST3
    PLUGIN_MANUFACTURER_CODE Rifr
    PLUGIN_CODE Tsti
    PRODUCT_NAME "Riffra Test Instrument"
    NEEDS_WEB_BROWSER FALSE
    NEEDS_CURL FALSE)
  target_sources(riffra-test-instrument PRIVATE
    tests/support/TestVstPlugin.cpp)
  target_compile_definitions(riffra-test-instrument PRIVATE
    JUCE_VST3_CAN_REPLACE_VST2=0
    JUCE_USE_CURL=0
    JUCE_WEB_BROWSER=0)
  target_link_libraries(riffra-test-instrument PRIVATE
    juce::juce_audio_utils
    juce::juce_recommended_config_flags
    juce::juce_recommended_lto_flags
    juce::juce_recommended_warning_flags)
  juce_add_plugin(riffra-test-sidechain
    COMPANY_NAME Riffra
    IS_SYNTH FALSE
    NEEDS_MIDI_INPUT FALSE
    NEEDS_MIDI_OUTPUT FALSE
    FORMATS VST3
    PLUGIN_MANUFACTURER_CODE Rifr
    PLUGIN_CODE Tsts
    PRODUCT_NAME "Riffra Test Sidechain"
    NEEDS_WEB_BROWSER FALSE
    NEEDS_CURL FALSE)
  target_sources(riffra-test-sidechain PRIVATE
    tests/support/TestSidechainVstPlugin.cpp)
  target_compile_definitions(riffra-test-sidechain PRIVATE
    JUCE_VST3_CAN_REPLACE_VST2=0
    JUCE_USE_CURL=0
    JUCE_WEB_BROWSER=0)
  target_link_libraries(riffra-test-sidechain PRIVATE
    juce::juce_audio_utils
    juce::juce_recommended_config_flags
    juce::juce_recommended_lto_flags
    juce::juce_recommended_warning_flags)
  add_executable(riffra-real-vst-runtime-test
    tests/plugins/RealVstRuntimeTest.cpp)
  target_link_libraries(riffra-real-vst-runtime-test PRIVATE
    riffra-engine-core
    juce::juce_audio_devices)
  add_dependencies(riffra-real-vst-runtime-test
    riffra-test-effect_VST3
    riffra-test-instrument_VST3)
  if(MSVC)
    target_compile_options(riffra-real-vst-runtime-test PRIVATE ${RIFFRA_MSVC_WARNINGS})
  endif()

  get_target_property(RIFFRA_TEST_EFFECT_BUNDLE
    riffra-test-effect_VST3 JUCE_PLUGIN_ARTEFACT_FILE)
  get_target_property(RIFFRA_TEST_INSTRUMENT_BUNDLE
    riffra-test-instrument_VST3 JUCE_PLUGIN_ARTEFACT_FILE)
  get_target_property(RIFFRA_TEST_SIDECHAIN_BUNDLE
    riffra-test-sidechain_VST3 JUCE_PLUGIN_ARTEFACT_FILE)

  add_test(
    NAME PluginScannerTest.RiffraTestEffect
    COMMAND riffra-plugin-scan --validate-load "${RIFFRA_TEST_EFFECT_BUNDLE}")
  add_test(
    NAME PluginScannerTest.RiffraTestInstrument
    COMMAND riffra-plugin-scan --validate-load "${RIFFRA_TEST_INSTRUMENT_BUNDLE}")
  add_test(
    NAME PluginScannerTest.RiffraTestSidechain
    COMMAND riffra-plugin-scan --validate-load "${RIFFRA_TEST_SIDECHAIN_BUNDLE}")
  add_test(
    NAME PluginScannerTest.ParameterStateAndDisplay
    COMMAND ${CMAKE_COMMAND}
      "-DSCAN=$<TARGET_FILE:riffra-plugin-scan>"
      "-DBUNDLE=${RIFFRA_TEST_EFFECT_BUNDLE}"
      "-DREQUEST=${CMAKE_CURRENT_BINARY_DIR}/parameter-probe-test.json"
      -P "${CMAKE_CURRENT_SOURCE_DIR}/tests/plugins/PluginParameterProbeTest.cmake")
  set_tests_properties(PluginScannerTest.ParameterStateAndDisplay PROPERTIES TIMEOUT 40)

  add_test(
    NAME RealVstRuntimeTest.LoadsMultipleRuntimeRoles
    COMMAND riffra-real-vst-runtime-test
      "${RIFFRA_TEST_EFFECT_BUNDLE}"
      "${RIFFRA_TEST_INSTRUMENT_BUNDLE}")

  add_test(
    NAME RenderProtocolIsolation.KeepsPluginOutputOutOfProtocolStdout
    COMMAND ${CMAKE_COMMAND}
      "-DRENDER=$<TARGET_FILE:riffra-render>"
      "-DBUNDLE=${RIFFRA_TEST_EFFECT_BUNDLE}"
      "-DDESTINATION=${CMAKE_CURRENT_BINARY_DIR}/render-protocol-isolation.wav"
      -P "${CMAKE_CURRENT_SOURCE_DIR}/tests/render/RenderProtocolIsolationTest.cmake")
  add_test(
    NAME PluginScanProtocolIsolation.KeepsPluginOutputOutOfProtocolStdout
    COMMAND ${CMAKE_COMMAND}
      "-DSCAN=$<TARGET_FILE:riffra-plugin-scan>"
      "-DBUNDLE=${RIFFRA_TEST_EFFECT_BUNDLE}"
      -P "${CMAKE_CURRENT_SOURCE_DIR}/tests/plugins/PluginScanProtocolIsolationTest.cmake")
  set_tests_properties(
    RenderProtocolIsolation.KeepsPluginOutputOutOfProtocolStdout
    PluginScanProtocolIsolation.KeepsPluginOutputOutOfProtocolStdout
    PROPERTIES ENVIRONMENT "RIFFRA_TEST_PLUGIN_STDOUT=1")

  FetchContent_Declare(
    googletest
    GIT_REPOSITORY https://github.com/google/googletest.git
    GIT_TAG v1.17.0
    GIT_SHALLOW TRUE
  )
  FetchContent_MakeAvailable(googletest)

  add_executable(riffra-audio-tests)
  target_sources(riffra-audio-tests PRIVATE
    tests/app/AudioCommandDispatcherTest.cpp
    tests/app/AudioStatusBuilderTest.cpp
    tests/app/RuntimeLifecycleExecutorTest.cpp
    tests/automation/AutomationRuntimeTest.cpp
    tests/concurrency/BoundedMpmcQueueTest.cpp
    tests/concurrency/RealtimeCommandQueueTest.cpp
    tests/concurrency/SeqLockFrameTest.cpp
    tests/contract/ExecutionGraphContractTest.cpp
    tests/contract/SidecarContractTest.cpp
    tests/contract/SidecarMessageFixtureTest.cpp
    tests/device/AudioDeviceControllerTest.cpp
    tests/effects/AmbientReverbProcessorTest.cpp
    tests/effects/BitcrusherProcessorTest.cpp
    tests/effects/ChorusProcessorTest.cpp
    tests/effects/ClipperProcessorTest.cpp
    tests/effects/CompressorProcessorTest.cpp
    tests/effects/DriveSaturatorProcessorTest.cpp
    tests/effects/DelayProcessorTest.cpp
    tests/effects/EqProcessorTest.cpp
    tests/effects/FilterProcessorTest.cpp
    tests/effects/FlangerProcessorTest.cpp
    tests/effects/InternalDspPrimitivesTest.cpp
    tests/effects/InternalEffectIntegrationTest.cpp
    tests/effects/InternalEffectSmokeTest.cpp
    tests/effects/CharacterCompressorProcessorTest.cpp
    tests/effects/PhaserProcessorTest.cpp
    tests/effects/PlateReverbProcessorTest.cpp
    tests/effects/TapeSaturatorProcessorTest.cpp
    tests/effects/TransientShaperProcessorTest.cpp
    tests/effects/UtilityProcessorTest.cpp
    tests/effects/WavefoldSaturatorProcessorTest.cpp
    tests/device/AudioDeviceServiceTest.cpp
    tests/device/MidiInputServiceTest.cpp
    tests/instruments/SonalloyInstrumentRuntimeTest.cpp
    tests/pipeline/AudioMetricsTest.cpp
    tests/pipeline/AudioRenderPipelineTest.cpp
    tests/pipeline/AudioSafetyDspTest.cpp
    tests/plugins/CrashBreadcrumbTest.cpp
    tests/plugins/PluginChainInternalEffectTest.cpp
    tests/plugins/PluginChainTest.cpp
    tests/plugins/PluginEditorHostTest.cpp
    tests/plugins/PluginRackTest.cpp
    tests/preview/InstrumentPreviewSessionTest.cpp
    tests/preview/PluginAuditionTest.cpp
    tests/preview/PreviewEngineTest.cpp
    tests/rig/RigEngineTest.cpp
    tests/protocol/AudioProtocolTest.cpp
    tests/protocol/CommandResponderTest.cpp
    tests/recording/ArrangeRecordingSessionTest.cpp
    tests/recording/RecordingCaptureRuntimeTest.cpp
    tests/recording/RecordingSessionTest.cpp
    tests/render/OfflineRendererTest.cpp
    tests/timeline/ArrangementGraphTest.cpp
    tests/timeline/MetronomeClicksTest.cpp
    tests/timeline/MidiSchedulerTest.cpp
    tests/timeline/MixerRoutingTest.cpp
    tests/timeline/TimelineDeviceTest.cpp
    tests/timeline/TimelineMidiTest.cpp
    tests/timeline/TimelineMixTest.cpp
    tests/timeline/TimelineReadAheadSourceTest.cpp
    tests/timeline/TimelineRealtimeTest.cpp
    tests/timeline/TimelineRecordingTest.cpp
    tests/timeline/TimelineSnapshotTest.cpp
    tests/timeline/TimelineTransportTest.cpp
    tests/timeline/TrackProcessingPoolTest.cpp
  )
  target_link_libraries(riffra-audio-tests PRIVATE
    riffra-serve-core
    GTest::gtest_main
  )
  target_include_directories(riffra-audio-tests PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/tests
  )
  target_compile_definitions(riffra-audio-tests PRIVATE
    RIFFRA_TEST_EFFECT_BUNDLE_PATH="${RIFFRA_TEST_EFFECT_BUNDLE}"
    RIFFRA_TEST_INSTRUMENT_BUNDLE_PATH="${RIFFRA_TEST_INSTRUMENT_BUNDLE}"
    RIFFRA_TEST_SIDECHAIN_BUNDLE_PATH="${RIFFRA_TEST_SIDECHAIN_BUNDLE}"
    RIFFRA_CONTRACT_FIXTURE_DIR="${CMAKE_CURRENT_SOURCE_DIR}/../../contracts/execution-graph"
    RIFFRA_SIDECAR_FIXTURE_DIR="${CMAKE_CURRENT_SOURCE_DIR}/../../contracts/sidecar"
    RIFFRA_SONALLOY_TEST_PRESET_ROOT="${RIFFRA_BUILTIN_RESOURCE_ROOT}"
    RIFFRA_SONALLOY_TEST_SOURCE_RELEASE="${RIFFRA_SONALLOY_SOURCE_RELEASE}")
  add_dependencies(riffra-audio-tests riffra-builtin-resource-stage)
  if(NOT RIFFRA_SANITIZER STREQUAL "thread")
    add_dependencies(riffra-audio-tests riffra-test-effect_VST3 riffra-test-instrument_VST3
      riffra-test-sidechain_VST3)
  endif()
  # Sanitizers own the allocator, so allocation tracking is only linked without them.
  if(UNIX AND NOT APPLE AND NOT RIFFRA_SANITIZER)
    target_compile_definitions(riffra-audio-tests PRIVATE RIFFRA_TRACK_MALLOC=1)
    target_link_options(riffra-audio-tests PRIVATE "-Wl,--wrap=malloc")
  endif()
  # JUCE definitions come through riffra-serve-core's PUBLIC interface.
  if(MSVC)
    target_compile_options(riffra-audio-tests PRIVATE ${RIFFRA_MSVC_WARNINGS})
  endif()

  # Run the suite in one process instead of launching the executable once per
  # test; process startup cost dominates on Windows.
  add_test(
    NAME riffra-audio-tests
    COMMAND riffra-audio-tests
      --gtest_filter=-SonalloyInstrumentRuntimeTest.CompilesAndPlaysEveryReleasedPreset:TimelineEngineTest.StreamsALongLoopRecordingWithoutPreallocatingRam)
  add_test(
    NAME SonalloyInstrumentRuntimeTest.CompilesAndPlaysEveryReleasedPreset
    COMMAND riffra-audio-tests
      --gtest_filter=SonalloyInstrumentRuntimeTest.CompilesAndPlaysEveryReleasedPreset)
  set_tests_properties(
    SonalloyInstrumentRuntimeTest.CompilesAndPlaysEveryReleasedPreset
    PROPERTIES LABELS slow)

  # A short loop replayed hundreds of times takes minutes and is only meaningful
  # on main and on demand.
  add_test(
    NAME TimelineEngineTest.StreamsALongLoopRecordingWithoutPreallocatingRam
    COMMAND riffra-audio-tests
      --gtest_filter=TimelineEngineTest.StreamsALongLoopRecordingWithoutPreallocatingRam)
  set_tests_properties(
    TimelineEngineTest.StreamsALongLoopRecordingWithoutPreallocatingRam
    PROPERTIES LABELS slow)

  add_executable(riffra-audio-benchmarks EXCLUDE_FROM_ALL
    tests/instruments/SonalloyInstrumentRuntimeBenchmarkTest.cpp)
  target_link_libraries(riffra-audio-benchmarks PRIVATE
    riffra-serve-core
    GTest::gtest_main)
  target_include_directories(riffra-audio-benchmarks PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/tests
  )
  target_compile_definitions(riffra-audio-benchmarks PRIVATE
    RIFFRA_SONALLOY_TEST_PRESET_ROOT="${RIFFRA_BUILTIN_RESOURCE_ROOT}"
    RIFFRA_SONALLOY_TEST_SOURCE_RELEASE="${RIFFRA_SONALLOY_SOURCE_RELEASE}")
  add_dependencies(riffra-audio-benchmarks riffra-builtin-resource-stage)
  if(MSVC)
    target_compile_options(riffra-audio-benchmarks PRIVATE ${RIFFRA_MSVC_WARNINGS})
  endif()
endif()

# Sidecar names must match Tauri's externalBin resolution:
# binaries/<name>-<target-triple>(.exe). The default follows the host platform;
# override with -DRIFFRA_TARGET_TRIPLE=<triple> when cross-compiling.
if(NOT DEFINED RIFFRA_TARGET_TRIPLE)
    set(RIFFRA_TARGET_PROCESSOR "${CMAKE_SYSTEM_PROCESSOR}")
    if(NOT RIFFRA_TARGET_PROCESSOR)
        set(RIFFRA_TARGET_PROCESSOR "${CMAKE_HOST_SYSTEM_PROCESSOR}")
    endif()

    if(CMAKE_SYSTEM_NAME STREQUAL "Windows")
        set(RIFFRA_TARGET_TRIPLE "x86_64-pc-windows-msvc")
    elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
        if(RIFFRA_TARGET_PROCESSOR MATCHES "^(x86_64|AMD64|amd64)$")
            set(RIFFRA_TARGET_TRIPLE "x86_64-unknown-linux-gnu")
        elseif(RIFFRA_TARGET_PROCESSOR MATCHES "^(aarch64|ARM64|arm64)$")
            set(RIFFRA_TARGET_TRIPLE "aarch64-unknown-linux-gnu")
        else()
            message(FATAL_ERROR
                "Set RIFFRA_TARGET_TRIPLE for unsupported Linux processor: ${RIFFRA_TARGET_PROCESSOR}")
        endif()
    elseif(CMAKE_SYSTEM_NAME STREQUAL "Darwin")
        if(RIFFRA_TARGET_PROCESSOR MATCHES "^(aarch64|ARM64|arm64)$")
            set(RIFFRA_TARGET_TRIPLE "aarch64-apple-darwin")
        else()
            set(RIFFRA_TARGET_TRIPLE "x86_64-apple-darwin")
        endif()
    else()
        message(FATAL_ERROR
            "Set RIFFRA_TARGET_TRIPLE for unsupported platform: ${CMAKE_SYSTEM_NAME}")
    endif()
endif()
if(CMAKE_SYSTEM_NAME STREQUAL "Windows")
    set(RIFFRA_BINARY_SUFFIX ".exe")
else()
    set(RIFFRA_BINARY_SUFFIX "")
endif()

# The repository build scripts also install unsuffixed copies beside the
# headless CLI artifact. A distribution can disable this by leaving the
# destination empty and still install the Tauri bundle copies below.
set(RIFFRA_HEADLESS_BINARIES_DESTINATION "" CACHE STRING
  "Relative install destination for unsuffixed headless sidecars")

set(RIFFRA_HEADLESS_RESOURCES_DESTINATION "" CACHE STRING
  "Relative install destination for headless built-in instrument resources")

foreach(sidecar IN ITEMS riffra-audio riffra-plugin-scan riffra-render)
  install(PROGRAMS $<TARGET_FILE:${sidecar}>
      DESTINATION "apps/desktop/src-tauri/binaries"
      RENAME "${sidecar}-${RIFFRA_TARGET_TRIPLE}${RIFFRA_BINARY_SUFFIX}"
      COMPONENT riffra-sidecars
  )
  if(RIFFRA_HEADLESS_BINARIES_DESTINATION)
    install(PROGRAMS $<TARGET_FILE:${sidecar}>
        DESTINATION "${RIFFRA_HEADLESS_BINARIES_DESTINATION}"
        RENAME "${sidecar}${RIFFRA_BINARY_SUFFIX}"
        COMPONENT riffra-sidecars
    )
  endif()
endforeach()

install(PROGRAMS "$<TARGET_FILE:sonalloy::cli>"
    DESTINATION "apps/desktop/src-tauri/binaries"
    RENAME "sonalloy-${RIFFRA_TARGET_TRIPLE}${RIFFRA_BINARY_SUFFIX}"
    COMPONENT riffra-sidecars
)
if(RIFFRA_HEADLESS_BINARIES_DESTINATION)
  install(PROGRAMS "$<TARGET_FILE:sonalloy::cli>"
      DESTINATION "${RIFFRA_HEADLESS_BINARIES_DESTINATION}"
      RENAME "sonalloy${RIFFRA_BINARY_SUFFIX}"
      COMPONENT riffra-sidecars
  )
endif()

install(DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}/riffra-resources/instruments/builtin/"
    DESTINATION "apps/desktop/src-tauri/resources/instruments/builtin"
    COMPONENT riffra-sidecars
)
if(RIFFRA_HEADLESS_RESOURCES_DESTINATION)
  install(DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}/riffra-resources/instruments/builtin/"
      DESTINATION "${RIFFRA_HEADLESS_RESOURCES_DESTINATION}/riffra-resources/instruments/builtin"
      COMPONENT riffra-sidecars
  )
endif()
install(FILES
    "${RIFFRA_THIRD_PARTY_NOTICES}"
    "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/LICENSE-MIT"
    "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/LICENSE-APACHE"
    DESTINATION "apps/desktop/src-tauri/resources"
    COMPONENT riffra-sidecars
)
if(RIFFRA_HEADLESS_RESOURCES_DESTINATION)
  install(FILES
      "${RIFFRA_THIRD_PARTY_NOTICES}"
      "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/LICENSE-MIT"
      "${RIFFRA_BUILTIN_RESOURCE_STAGE_ROOT}/LICENSE-APACHE"
      DESTINATION "${RIFFRA_HEADLESS_RESOURCES_DESTINATION}/riffra-resources"
      COMPONENT riffra-sidecars
  )
endif()
