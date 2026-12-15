#include "ContractReader.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <utility>

namespace riffra {

ContractReader::ContractReader(const juce::var& value, juce::String objectPath,
                               const std::initializer_list<const char*> expected,
                               juce::String& errorMessage)
    : source(value), path(std::move(objectPath)), error(errorMessage) {
    if (expected.size() > expectedKeys.size()) {
        if (error.isEmpty()) error = path + ": reader declares too many keys";
        return;
    }
    expectedKeyCount = expected.size();
    std::size_t index = 0;
    for (const auto* key : expected) expectedKeys[index++] = juce::Identifier(key);
    if (!source.isObject() && error.isEmpty()) error = path + ": expected object";
}

const juce::Identifier* ContractReader::declaredKey(const char* key) const noexcept {
    for (std::size_t index = 0; index < expectedKeyCount; ++index)
        if (expectedKeys[index] == juce::StringRef(key)) return &expectedKeys[index];
    return nullptr;
}

juce::String ContractReader::fieldPath(const char* key) const {
    return path.isEmpty() ? juce::String(key) : path + "." + key;
}

bool ContractReader::fail(const char* key, const juce::String& message) {
    if (error.isEmpty()) error = fieldPath(key) + ": " + message;
    return false;
}

bool ContractReader::read(const char* key, juce::var& output) {
    if (!error.isEmpty()) return false;
    const auto* const declared = declaredKey(key);
    if (declared == nullptr) return fail(key, "reader did not declare this key");
    const auto* const object = source.getDynamicObject();
    const auto* const found =
        object != nullptr ? object->getProperties().getVarPointer(*declared) : nullptr;
    if (found == nullptr) return fail(key, "missing required key");
    for (std::size_t index = 0; index < expectedKeyCount; ++index)
        if (expectedKeys[index] == *declared) readKeys[index] = true;
    output = *found;
    return true;
}

bool ContractReader::value(const char* key, juce::var& output) { return read(key, output); }

bool ContractReader::object(const char* key, juce::var& output) {
    if (!read(key, output)) return false;
    return output.isObject() || fail(key, "expected object");
}

bool ContractReader::optionalObject(const char* key, std::optional<juce::var>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (item.isVoid()) {
        output.reset();
        return true;
    }
    if (!item.isObject()) return fail(key, "expected object or null");
    output = item;
    return true;
}

bool ContractReader::array(const char* key, juce::Array<juce::var>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (!item.isArray()) return fail(key, "expected array");
    output = *item.getArray();
    return true;
}

bool ContractReader::string(const char* key, juce::String& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (!item.isString()) return fail(key, "expected string");
    output = item.toString();
    return true;
}

bool ContractReader::optionalString(const char* key, std::optional<juce::String>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (item.isVoid()) {
        output.reset();
        return true;
    }
    if (!item.isString()) return fail(key, "expected string or null");
    output = item.toString();
    return true;
}

bool ContractReader::boolean(const char* key, bool& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (!item.isBool()) return fail(key, "expected boolean");
    output = static_cast<bool>(item);
    return true;
}

bool ContractReader::number(const char* key, double& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (!item.isDouble() && !item.isInt() && !item.isInt64()) return fail(key, "expected number");
    output = static_cast<double>(item);
    if (!std::isfinite(output)) return fail(key, "number must be finite");
    return true;
}

bool ContractReader::optionalNumber(const char* key, std::optional<double>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (item.isVoid()) {
        output.reset();
        return true;
    }
    double value = 0.0;
    if (!number(key, value)) return false;
    output = value;
    return true;
}

bool ContractReader::signed32(const char* key, std::int32_t& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (!item.isInt() && !item.isInt64()) return fail(key, "expected integer");
    const auto numberValue = static_cast<juce::int64>(item);
    if (numberValue < std::numeric_limits<std::int32_t>::min() ||
        numberValue > std::numeric_limits<std::int32_t>::max())
        return fail(key, "integer is outside i32 range");
    output = static_cast<std::int32_t>(numberValue);
    return true;
}

bool ContractReader::unsignedInteger(const char* key, std::uint64_t& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (!item.isInt() && !item.isInt64()) return fail(key, "expected integer");
    const auto numberValue = static_cast<juce::int64>(item);
    if (numberValue < 0) return fail(key, "integer must be non-negative");
    output = static_cast<std::uint64_t>(numberValue);
    return true;
}

bool ContractReader::optionalUnsignedInteger(const char* key,
                                             std::optional<std::uint64_t>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (item.isVoid()) {
        output.reset();
        return true;
    }
    std::uint64_t value = 0;
    if (!unsignedInteger(key, value)) return false;
    output = value;
    return true;
}

bool ContractReader::unsigned32(const char* key, std::uint32_t& output) {
    std::uint64_t value = 0;
    if (!unsignedInteger(key, value)) return false;
    if (value > std::numeric_limits<std::uint32_t>::max())
        return fail(key, "integer exceeds u32 range");
    output = static_cast<std::uint32_t>(value);
    return true;
}

bool ContractReader::optionalUnsigned32(const char* key, std::optional<std::uint32_t>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (item.isVoid()) {
        output.reset();
        return true;
    }
    std::uint32_t value = 0;
    if (!unsigned32(key, value)) return false;
    output = value;
    return true;
}

bool ContractReader::unsigned8(const char* key, std::uint8_t& output) {
    std::uint64_t value = 0;
    if (!unsignedInteger(key, value)) return false;
    if (value > std::numeric_limits<std::uint8_t>::max())
        return fail(key, "integer exceeds u8 range");
    output = static_cast<std::uint8_t>(value);
    return true;
}

bool ContractReader::optionalUnsigned8(const char* key, std::optional<std::uint8_t>& output) {
    juce::var item;
    if (!read(key, item)) return false;
    if (item.isVoid()) {
        output.reset();
        return true;
    }
    if (!item.isInt() && !item.isInt64()) return fail(key, "expected integer or null");
    const auto numberValue = static_cast<juce::int64>(item);
    if (numberValue < 0 || numberValue > std::numeric_limits<std::uint8_t>::max())
        return fail(key, "integer is outside u8 range");
    output = static_cast<std::uint8_t>(numberValue);
    return true;
}

bool ContractReader::finish() {
    if (!error.isEmpty()) return false;
    const auto* object = source.getDynamicObject();
    if (object == nullptr) return false;
    for (std::size_t index = 0; index < expectedKeyCount; ++index) {
        if (!readKeys[index])
            return fail(expectedKeys[index].toString().toRawUTF8(), "missing required key");
    }
    const auto& properties = object->getProperties();
    const auto declared = [this](const juce::Identifier& name) {
        return std::find(expectedKeys.begin(), expectedKeys.begin() + expectedKeyCount, name) !=
               expectedKeys.begin() + expectedKeyCount;
    };
    for (int index = 0; index < properties.size(); ++index) {
        const auto name = properties.getName(index);
        if (declared(name)) continue;
        if (error.isEmpty())
            error =
                (path.isEmpty() ? name.toString() : path + "." + name.toString()) + ": unknown key";
        return false;
    }
    return true;
}

}  // namespace riffra
