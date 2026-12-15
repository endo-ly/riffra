#pragma once

#include <JuceHeader.h>

#include <array>
#include <cstdint>
#include <initializer_list>
#include <optional>

namespace riffra {

/// Reads one JSON object while enforcing its complete declared key set.
class ContractReader final {
public:
    ContractReader(const juce::var& value, juce::String path,
                   std::initializer_list<const char*> expectedKeys, juce::String& error);

    [[nodiscard]] bool value(const char* key, juce::var& output);
    [[nodiscard]] bool object(const char* key, juce::var& output);
    [[nodiscard]] bool optionalObject(const char* key, std::optional<juce::var>& output);
    [[nodiscard]] bool array(const char* key, juce::Array<juce::var>& output);
    [[nodiscard]] bool string(const char* key, juce::String& output);
    [[nodiscard]] bool optionalString(const char* key, std::optional<juce::String>& output);
    [[nodiscard]] bool boolean(const char* key, bool& output);
    [[nodiscard]] bool number(const char* key, double& output);
    [[nodiscard]] bool optionalNumber(const char* key, std::optional<double>& output);
    [[nodiscard]] bool signed32(const char* key, std::int32_t& output);
    [[nodiscard]] bool unsignedInteger(const char* key, std::uint64_t& output);
    [[nodiscard]] bool optionalUnsignedInteger(const char* key,
                                               std::optional<std::uint64_t>& output);
    [[nodiscard]] bool unsigned32(const char* key, std::uint32_t& output);
    [[nodiscard]] bool optionalUnsigned32(const char* key, std::optional<std::uint32_t>& output);
    [[nodiscard]] bool unsigned8(const char* key, std::uint8_t& output);
    [[nodiscard]] bool optionalUnsigned8(const char* key, std::optional<std::uint8_t>& output);
    [[nodiscard]] bool finish();

private:
    /// A Track, the widest contract object, declares 17 keys.
    static constexpr std::size_t kMaximumExpectedKeys = 24;

    [[nodiscard]] bool read(const char* key, juce::var& output);
    [[nodiscard]] bool fail(const char* key, const juce::String& message);
    [[nodiscard]] juce::String fieldPath(const char* key) const;
    /// Declared identifier of `key`, or nullptr when the reader does not declare it.
    [[nodiscard]] const juce::Identifier* declaredKey(const char* key) const noexcept;

    const juce::var& source;
    juce::String path;
    std::array<juce::Identifier, kMaximumExpectedKeys> expectedKeys;
    std::array<bool, kMaximumExpectedKeys> readKeys{};
    std::size_t expectedKeyCount = 0;
    juce::String& error;
};

}  // namespace riffra
