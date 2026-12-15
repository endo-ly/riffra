#!/usr/bin/env python3
"""Generate C++ wire structs and strict JSON codecs from the Rust contract schema."""

from __future__ import annotations

import argparse
import json
import keyword
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_SCHEMA = ROOT / "contracts" / "schema" / "contracts.schema.json"
DEFAULT_OUTPUT = ROOT / "native" / "audio-engine" / "src" / "contract" / "generated"

CPP_KEYWORDS = {
    "alignas",
    "alignof",
    "and",
    "and_eq",
    "asm",
    "auto",
    "bitand",
    "bitor",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "char8_t",
    "char16_t",
    "char32_t",
    "class",
    "compl",
    "concept",
    "const",
    "consteval",
    "constexpr",
    "constinit",
    "const_cast",
    "continue",
    "co_await",
    "co_return",
    "co_yield",
    "decltype",
    "default",
    "delete",
    "do",
    "double",
    "dynamic_cast",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "float",
    "for",
    "friend",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "not",
    "not_eq",
    "nullptr",
    "operator",
    "or",
    "or_eq",
    "private",
    "protected",
    "public",
    "register",
    "reinterpret_cast",
    "requires",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "static_cast",
    "struct",
    "switch",
    "template",
    "this",
    "thread_local",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "unsigned",
    "using",
    "virtual",
    "void",
    "volatile",
    "wchar_t",
    "while",
    "xor",
    "xor_eq",
} | set(keyword.kwlist)


def cpp_identifier(name: str) -> str:
    sanitized = re.sub(r"[^0-9A-Za-z_]", "_", name)
    if not sanitized or sanitized[0].isdigit():
        sanitized = "_" + sanitized
    if sanitized in CPP_KEYWORDS:
        sanitized += "_"
    return sanitized


def enum_identifier(value: str) -> str:
    return cpp_identifier(value)


def variant_type_name(value: str) -> str:
    parts = [part for part in re.split(r"[^0-9A-Za-z]+", value) if part]
    if not parts:
        raise ValueError(f"cannot derive a C++ variant name from {value!r}")
    name = "".join(part[:1].upper() + part[1:] for part in parts)
    if name in CPP_KEYWORDS:
        name += "_"
    return name


def child_path(path: str, key: str) -> str:
    return f'childPath({path}, "{key}")'


class SchemaModel:
    def __init__(self, schema: dict):
        self.schema = schema
        self.defs: dict[str, dict] = schema["$defs"]
        roots = schema.get("x-riffra-roots", [])
        self.execution_roots = [
            root["name"] for root in roots if root.get("group") == "execution"
        ]
        if not self.execution_roots:
            raise ValueError("schema metadata has no execution contract roots")
        self.kinds: dict[str, str] = {}
        self.variants: dict[str, list[dict]] = {}
        self.special: set[str] = set()
        self._classify()

    def _classify(self) -> None:
        for name, definition in self.defs.items():
            if name == "AutomationInterpolation":
                self.kinds[name] = "mixed_union"
                self.special.add(name)
            elif "enum" in definition:
                self.kinds[name] = "enum"
            elif "oneOf" in definition:
                branches = definition["oneOf"]
                if all(
                    isinstance(branch, dict)
                    and branch.get("type") == "string"
                    and ("const" in branch or "enum" in branch)
                    for branch in branches
                ):
                    self.kinds[name] = "enum"
                elif all(
                    isinstance(branch, dict) and branch.get("type") == "object"
                    for branch in branches
                ):
                    discriminator = self._common_discriminator(branches)
                    if discriminator is None:
                        raise ValueError(f"unsupported oneOf in {name}")
                    self.kinds[name] = "tagged_union"
                    self.variants[name] = self._build_variants(name, discriminator, branches)
                else:
                    raise ValueError(f"unsupported oneOf in {name}")
            elif definition.get("type") == "object":
                self.kinds[name] = "object"
            elif definition.get("type") in {"string", "boolean", "integer", "number"}:
                self.kinds[name] = "alias"
            else:
                raise ValueError(f"unsupported definition {name}: {definition}")

    @staticmethod
    def _common_discriminator(branches: list[dict]) -> str | None:
        candidate: str | None = None
        for branch in branches:
            properties = branch.get("properties", {})
            found = [
                key
                for key, prop in properties.items()
                if isinstance(prop, dict)
                and prop.get("type") == "string"
                and isinstance(prop.get("const"), str)
            ]
            if candidate is None:
                candidate = found[0] if found else None
            elif candidate not in found:
                return None
        return candidate

    @staticmethod
    def _build_variants(name: str, discriminator: str, branches: list[dict]) -> list[dict]:
        variants: list[dict] = []
        seen: dict[str, str] = {}
        for branch in branches:
            tag = branch["properties"][discriminator]["const"]
            type_name = variant_type_name(tag)
            if type_name in seen:
                raise ValueError(
                    f"duplicate variant type {type_name} in {name}: {seen[type_name]} and {tag}"
                )
            seen[type_name] = tag
            properties = {
                key: schema
                for key, schema in branch.get("properties", {}).items()
                if key != discriminator
            }
            required = [key for key in branch.get("required", []) if key != discriminator]
            variants.append(
                {
                    "tag": tag,
                    "type_name": type_name,
                    "properties": properties,
                    "required": required,
                }
            )
        return variants

    def refs_in(self, schema: dict) -> set[str]:
        refs: set[str] = set()
        if not isinstance(schema, dict):
            return refs
        if "$ref" in schema:
            refs.add(schema["$ref"].split("/")[-1])
        for key in ("properties",):
            if key in schema:
                for value in schema[key].values():
                    refs |= self.refs_in(value)
        for key in ("items",):
            if key in schema:
                refs |= self.refs_in(schema[key])
        for key in ("oneOf", "anyOf"):
            if key in schema:
                for branch in schema[key]:
                    refs |= self.refs_in(branch)
        return refs

    def dependency_closure(self, roots: list[str]) -> set[str]:
        result: set[str] = set()
        pending = list(roots)
        while pending:
            name = pending.pop()
            if name in result:
                continue
            result.add(name)
            pending.extend(sorted(self.refs_in(self.defs[name]) - result))
        return result

    def partition(self) -> tuple[set[str], set[str]]:
        execution = self.dependency_closure(self.execution_roots)
        protocol = set(self.defs) - execution
        return execution, protocol

    def sorted_names(self, names: set[str]) -> list[str]:
        deps: dict[str, set[str]] = {}
        for name in names:
            deps[name] = self.refs_in(self.defs[name]) & names - {name}
        ordered: list[str] = []
        visiting: set[str] = set()
        visited: set[str] = set()

        def visit(name: str) -> None:
            if name in visited:
                return
            if name in visiting:
                raise ValueError(f"cyclic schema dependency involving {name}")
            visiting.add(name)
            for dependency in sorted(deps[name]):
                visit(dependency)
            visiting.remove(name)
            visited.add(name)
            ordered.append(name)

        for name in sorted(names):
            visit(name)
        return ordered

    def unwrap_nullable(self, schema: dict) -> tuple[bool, dict]:
        schema_type = schema.get("type")
        if isinstance(schema_type, list) and "null" in schema_type:
            remaining = [item for item in schema_type if item != "null"]
            if len(remaining) != 1:
                raise ValueError(f"unsupported nullable type: {schema}")
            inner = dict(schema)
            inner["type"] = remaining[0]
            return True, inner
        if "anyOf" in schema:
            branches = schema["anyOf"]
            if len(branches) == 2 and sum(1 for branch in branches if branch.get("type") == "null") == 1:
                inner = next(branch for branch in branches if branch.get("type") != "null")
                merged = dict(inner)
                if "description" in schema:
                    merged.setdefault("description", schema["description"])
                return True, merged
        return False, schema

    def is_json_value(self, schema: dict) -> bool:
        if not isinstance(schema, dict):
            return False
        if "description" in schema and not any(
            key in schema for key in ("type", "$ref", "oneOf", "anyOf", "enum", "const")
        ):
            return True
        return not any(key in schema for key in ("type", "$ref", "oneOf", "anyOf", "enum", "const"))

    def cpp_type(self, schema: dict, current_file: set[str]) -> str:
        nullable, inner = self.unwrap_nullable(schema)
        base = self.cpp_type_nonnull(inner, current_file)
        return f"std::optional<{base}>" if nullable else base

    def cpp_type_nonnull(self, schema: dict, current_file: set[str]) -> str:
        if "$ref" in schema:
            ref = schema["$ref"].split("/")[-1]
            if self.kinds[ref] == "alias":
                return self.cpp_type_nonnull(self.defs[ref], current_file)
            return ref
        if self.is_json_value(schema):
            return "juce::var"
        schema_type = schema.get("type")
        if schema_type == "string":
            return "juce::String"
        if schema_type == "boolean":
            return "bool"
        if schema_type == "integer":
            fmt = schema.get("format")
            return {
                "uint8": "std::uint8_t",
                "uint16": "std::uint16_t",
                "uint32": "std::uint32_t",
                "uint64": "std::uint64_t",
                "int8": "std::int8_t",
                "int16": "std::int16_t",
                "int32": "std::int32_t",
                "int64": "std::int64_t",
            }[fmt]
        if schema_type == "number":
            return "float" if schema.get("format") == "float" else "double"
        if schema_type == "array":
            return f"std::vector<{self.cpp_type(schema['items'], current_file)}>"
        if schema_type == "object":
            raise ValueError(f"inline object property is not supported: {schema}")
        raise ValueError(f"unsupported schema node: {schema}")

    def enum_values(self, name: str) -> list[str]:
        definition = self.defs[name]
        values: list[str] = []
        if "enum" in definition:
            values = list(definition["enum"])
        else:
            for branch in definition["oneOf"]:
                if "const" in branch:
                    values.append(branch["const"])
                else:
                    values.extend(branch["enum"])
        if len(values) != len(set(values)):
            raise ValueError(f"duplicate enum value in {name}")
        return values


class CppGenerator:
    def __init__(self, model: SchemaModel):
        self.model = model

    def generate(self) -> dict[str, str]:
        execution, protocol = self.model.partition()
        execution_names = self.model.sorted_names(execution)
        protocol_names = self.model.sorted_names(protocol)
        files = {
            "ContractCodecSupport.gen.hpp": self.emit_support_header(),
            "ExecutionGraph.gen.hpp": self.emit_header(execution_names, "ExecutionGraph"),
            "ExecutionGraph.gen.cpp": self.emit_source(execution_names, "ExecutionGraph"),
            "SidecarProtocol.gen.hpp": self.emit_header(
                protocol_names, "SidecarProtocol"
            ),
            "SidecarProtocol.gen.cpp": self.emit_source(
                protocol_names, "SidecarProtocol", include_execution=True
            ),
        }
        return files

    def emit_support_header(self) -> str:
        return """// Generated by contracts/codegen/generate_cpp.py. Do not edit.
#pragma once

#include <JuceHeader.h>

#include <cmath>
#include <cstdint>
#include <initializer_list>
#include <limits>
#include <memory>
#include <optional>
#include <string_view>
#include <type_traits>
#include <utility>
#include <variant>
#include <vector>

namespace riffra::wire::detail {

inline juce::String childPath(const juce::String& path, const char* key) {
    const auto name = juce::String(key);
    return path.isEmpty() ? name : path + "." + name;
}

inline juce::String elementPath(const juce::String& path, const int index) {
    return path + "[" + juce::String(index) + "]";
}

[[nodiscard]] inline bool fail(juce::String& error, const juce::String& path,
                               const juce::String& message) {
    if (error.isEmpty()) error = path.isEmpty() ? message : path + ": " + message;
    return false;
}

[[nodiscard]] inline const juce::var* objectProperty(const juce::var& object, const char* key) {
    const auto* dynamic = object.getDynamicObject();
    if (dynamic == nullptr) return nullptr;
    return dynamic->getProperties().getVarPointer(juce::Identifier(key));
}

[[nodiscard]] inline bool readRequiredField(const juce::var& object, const char* key,
                                            const juce::String& path, juce::var& output,
                                            juce::String& error) {
    const auto* const found = objectProperty(object, key);
    if (found == nullptr) return fail(error, childPath(path, key), "missing required key");
    output = *found;
    return true;
}

[[nodiscard]] inline bool finishObject(const juce::var& value, const juce::String& path,
                                       const std::initializer_list<const char*> allowed,
                                       juce::String& error) {
    const auto* const object = value.getDynamicObject();
    if (object == nullptr) return true;
    const auto& properties = object->getProperties();
    for (int index = 0; index < properties.size(); ++index) {
        const auto name = properties.getName(index);
        bool known = false;
        for (const auto* key : allowed) {
            if (name == juce::StringRef(key)) {
                known = true;
                break;
            }
        }
        if (!known) {
            return fail(error, childPath(path, name.toString().toRawUTF8()), "unknown key");
        }
    }
    return true;
}

[[nodiscard]] inline bool decodeBoolValue(const juce::var& value, const juce::String& path,
                                          bool& output, juce::String& error) {
    if (!value.isBool()) return fail(error, path, "expected boolean");
    output = static_cast<bool>(value);
    return true;
}

[[nodiscard]] inline bool decodeStringValue(const juce::var& value, const juce::String& path,
                                            juce::String& output, juce::String& error) {
    if (!value.isString()) return fail(error, path, "expected string");
    output = value.toString();
    return true;
}

[[nodiscard]] inline bool decodeDoubleValue(const juce::var& value, const juce::String& path,
                                            double& output, juce::String& error) {
    if (!value.isDouble() && !value.isInt() && !value.isInt64())
        return fail(error, path, "expected number");
    const auto numeric = static_cast<double>(value);
    if (!std::isfinite(numeric)) return fail(error, path, "number must be finite");
    output = numeric;
    return true;
}

[[nodiscard]] inline bool decodeFloatValue(const juce::var& value, const juce::String& path,
                                           float& output, juce::String& error) {
    double numeric = 0.0;
    if (!decodeDoubleValue(value, path, numeric, error)) return false;
    const auto converted = static_cast<float>(numeric);
    if (!std::isfinite(converted)) return fail(error, path, "number exceeds float range");
    output = converted;
    return true;
}

template <typename T>
[[nodiscard]] bool decodeUnsignedValue(const juce::var& value, const juce::String& path,
                                       T& output, juce::String& error) {
    if (!value.isInt() && !value.isInt64()) return fail(error, path, "expected integer");
    const auto numeric = static_cast<juce::int64>(value);
    if (numeric < 0) return fail(error, path, "integer must be non-negative");
    if (static_cast<std::uint64_t>(numeric) >
        static_cast<std::uint64_t>(std::numeric_limits<T>::max()))
        return fail(error, path, "integer is outside range");
    output = static_cast<T>(numeric);
    return true;
}

template <typename T>
[[nodiscard]] bool decodeSignedValue(const juce::var& value, const juce::String& path,
                                     T& output, juce::String& error) {
    if (!value.isInt() && !value.isInt64()) return fail(error, path, "expected integer");
    const auto numeric = static_cast<juce::int64>(value);
    if (numeric < static_cast<juce::int64>(std::numeric_limits<T>::min()) ||
        numeric > static_cast<juce::int64>(std::numeric_limits<T>::max()))
        return fail(error, path, "integer is outside range");
    output = static_cast<T>(numeric);
    return true;
}

template <typename T, typename Encoder>
[[nodiscard]] juce::var encodeOptional(const std::optional<T>& value, Encoder encode) {
    return value.has_value() ? encode(*value) : juce::var();
}

template <typename T, typename Encoder>
[[nodiscard]] juce::var encodeArray(const std::vector<T>& items, Encoder encode) {
    juce::Array<juce::var> values;
    values.ensureStorageAllocated(static_cast<int>(items.size()));
    for (const auto& item : items) values.add(encode(item));
    return values;
}

class JsonObjectWriter final {
public:
    JsonObjectWriter() : object(new juce::DynamicObject()) {}

    JsonObjectWriter& set(const char* key, const juce::var& value) {
        object->setProperty(key, value);
        return *this;
    }

    [[nodiscard]] juce::var build() { return juce::var(object.release()); }

private:
    std::unique_ptr<juce::DynamicObject> object;
};

template <class... Visitors>
struct Overloaded : Visitors... {
    using Visitors::operator()...;
};
template <class... Visitors>
Overloaded(Visitors...) -> Overloaded<Visitors...>;

}  // namespace riffra::wire::detail
"""

    def emit_header(self, names: list[str], module_name: str) -> str:
        lines = [
            "// Generated by contracts/codegen/generate_cpp.py. Do not edit.",
            "#pragma once",
            "",
            "#include <JuceHeader.h>",
            "",
            "#include <cstdint>",
            "#include <optional>",
            "#include <variant>",
            "#include <vector>",
        ]
        if module_name == "SidecarProtocol":
            lines += ["", '#include "ExecutionGraph.gen.hpp"']
        lines += ["", "namespace riffra::wire {", ""]
        current = set(names)
        for name in names:
            definition = self.model.defs[name]
            kind = self.model.kinds[name]
            if kind == "alias":
                lines.append(
                    f"using {name} = {self.model.cpp_type_nonnull(definition, current)};"
                )
                lines.append("")
            elif kind == "enum":
                values = self.model.enum_values(name)
                lines.append(f"enum class {name} {{")
                for index, value in enumerate(values):
                    suffix = "," if index + 1 < len(values) else ""
                    lines.append(f"    {enum_identifier(value)}{suffix}")
                lines.append("};")
                lines.append("")
            elif kind == "object":
                lines += self.emit_struct_type(name, definition, current)
                lines.append("")
            elif kind == "tagged_union":
                lines += self.emit_tagged_union_type(name, current)
                lines.append("")
            elif kind == "mixed_union":
                lines += [
                    f"struct {name} final {{",
                    "    enum class Kind { linear, step, linearAmplitude };",
                    "    Kind kind = Kind::linear;",
                    "    double durationSeconds = 0.0;",
                    "};",
                ]
                lines.append("")
            else:
                raise ValueError(f"unhandled kind {kind}")
        # Codec declarations
        for name in names:
            if self.model.kinds[name] == "alias":
                continue
            lines.append(
                f"[[nodiscard]] bool decode{name}(const juce::var& value, const juce::String& path,"
            )
            lines.append(f"    {name}& output, juce::String& error);")
            lines.append(f"[[nodiscard]] juce::var encode{name}(const {name}& value);")
            lines.append("")
        lines.append("}  // namespace riffra::wire")
        lines.append("")
        return "\n".join(lines)

    def emit_struct_type(self, name: str, schema: dict, current: set[str]) -> list[str]:
        lines = [f"struct {name} final {{"]
        for prop_name, prop_schema in schema.get("properties", {}).items():
            field_type = self.model.cpp_type(prop_schema, current)
            lines.append(
                f"    {field_type} {cpp_identifier(prop_name)}{{}};"
            )
        lines.append("};")
        return lines

    def emit_tagged_union_type(self, name: str, current: set[str]) -> list[str]:
        lines = [f"struct {name} final {{"]
        variant_types: list[str] = []
        for variant in self.model.variants[name]:
            type_name = variant["type_name"]
            variant_types.append(type_name)
            lines.append(f"    struct {type_name} final {{")
            required = set(variant["required"])
            for prop_name, prop_schema in variant["properties"].items():
                field_type = self.model.cpp_type(prop_schema, current)
                lines.append(f"        {field_type} {cpp_identifier(prop_name)}{{}};")
            lines.append("    };")
        lines.append(
            f"    std::variant<{', '.join(variant_types)}> value = {variant_types[0]}{{}};"
        )
        lines.append("};")
        return lines

    def emit_source(
        self, names: list[str], module_name: str, include_execution: bool = False
    ) -> str:
        current = set(names)
        lines = [
            "// Generated by contracts/codegen/generate_cpp.py. Do not edit.",
            f'#include "{module_name}.gen.hpp"',
            '#include "ContractCodecSupport.gen.hpp"',
            "",
            "#include <utility>",
            "",
            "namespace riffra::wire {",
            "namespace {",
            "",
            "using namespace detail;",
            "",
        ]
        # Nested variant codecs (forward declarations / definitions)
        for name in names:
            if self.model.kinds[name] != "tagged_union":
                continue
            for variant in self.model.variants[name]:
                lines.extend(
                    self.emit_variant_codec(name, variant, current)
                )
                lines.append("")
        lines.append("}  // namespace")
        lines.append("")
        for name in names:
            kind = self.model.kinds[name]
            if kind == "alias":
                continue
            if kind == "enum":
                lines += self.emit_enum_codec(name)
            elif kind == "object":
                lines += self.emit_object_codec(name, self.model.defs[name], current, name)
            elif kind == "tagged_union":
                lines += self.emit_tagged_union_codec(name, current)
            elif kind == "mixed_union":
                lines += self.emit_mixed_union_codec(name)
            lines.append("")
        lines.append("}  // namespace riffra::wire")
        lines.append("")
        return "\n".join(lines)

    def emit_enum_codec(self, name: str) -> list[str]:
        values = self.model.enum_values(name)
        lines = [
            f"bool decode{name}(const juce::var& value, const juce::String& path, {name}& output,",
            "                       juce::String& error) {",
            '    if (!value.isString()) return fail(error, path, "expected string");',
            "    const auto text = value.toString();",
        ]
        for value in values:
            ident = enum_identifier(value)
            lines.append(f'    if (text == "{value}") {{ output = {name}::{ident}; return true; }}')
        lines.append('    return fail(error, path, "unknown value \\"" + text + "\\"");')
        lines.append("}")
        lines.append("")
        lines.append(f"juce::var encode{name}(const {name}& value) {{")
        lines.append("    switch (value) {")
        for value in values:
            ident = enum_identifier(value)
            lines.append(f'        case {name}::{ident}: return juce::var("{value}");')
        lines.append("    }")
        lines.append("    return juce::var();")
        lines.append("}")
        return lines

    def emit_variant_codec(self, union_name: str, variant: dict, current: set[str]) -> list[str]:
        type_name = variant["type_name"]
        cpp_type = f"{union_name}::{type_name}"
        fn_suffix = f"{union_name}_{type_name}"
        fields = [
            {
                "name": prop_name,
                "schema": prop_schema,
                "required": prop_name in set(variant["required"]),
            }
            for prop_name, prop_schema in variant["properties"].items()
        ]
        allowed = [f"\"{prop_name}\"" for prop_name in variant["properties"]]
        # The discriminator key is part of the object and is handled by the union decoder.
        # Pass it through by discovering the discriminator key from the union schema.
        discriminator = self.discriminator_for(union_name)
        allowed_with_discriminator = [f'"{discriminator}"'] + allowed
        lines = self.emit_object_decoder(
            f"decodeInline_{fn_suffix}",
            cpp_type,
            fields,
            allowed_with_discriminator,
            current,
            static=True,
        )
        lines.append("")
        lines += self.emit_object_encoder_fields(
            f"encodeInline_{fn_suffix}", cpp_type, fields, current, static=True
        )
        return lines

    def discriminator_for(self, union_name: str) -> str:
        definition = self.model.defs[union_name]
        branches = definition["oneOf"]
        discriminator = self.model._common_discriminator(branches)
        if discriminator is None:
            raise ValueError(f"no discriminator for {union_name}")
        return discriminator

    def emit_object_decoder(
        self,
        function_name: str,
        cpp_type: str,
        fields: list[dict],
        allowed_keys: list[str],
        current: set[str],
        static: bool,
    ) -> list[str]:
        prefix = "static " if static else ""
        lines = [
            f"{prefix}bool {function_name}(const juce::var& value, const juce::String& path,",
            f"                               {cpp_type}& output, juce::String& error) {{",
        ]
        if not fields:
            lines.append("    static_cast<void>(output);")
        lines.append('    if (!value.isObject()) return fail(error, path, "expected object");')
        uid = 0
        for field in fields:
            name = field["name"]
            ident = cpp_identifier(name)
            field_var = f"fieldValue{uid}"
            uid += 1
            if field["required"]:
                lines.append(f"    juce::var {field_var};")
                lines.append(
                    f'    if (!readRequiredField(value, "{name}", path, {field_var}, error))'
                    " return false;"
                )
                lines.append("    {")
                self.emit_decode_value(
                    field["schema"],
                    field_var,
                    child_path("path", name),
                    f"output.{ident}",
                    lines,
                    current,
                    uid,
                    "        ",
                )
                lines.append("    }")
                uid += 20
            else:
                lines.append(f"    if (objectProperty(value, \"{name}\") != nullptr) {{")
                lines.append(f"        juce::var {field_var};")
                lines.append(
                    f'        if (!readRequiredField(value, "{name}", path, {field_var}, error))'
                    " return false;"
                )
                self.emit_decode_value(
                    field["schema"],
                    field_var,
                    child_path("path", name),
                    f"output.{ident}",
                    lines,
                    current,
                    uid,
                    "        ",
                )
                lines.append("    } else {")
                field_type = self.model.cpp_type(field["schema"], current)
                if field_type.startswith("std::optional<"):
                    lines.append(f"        output.{ident}.reset();")
                else:
                    lines.append(f"        output.{ident} = {{}};")
                lines.append("    }")
                uid += 20
        allowed = ", ".join(allowed_keys)
        lines.append(f"    return finishObject(value, path, {{{allowed}}}, error);")
        lines.append("}")
        return lines

    def emit_object_encoder_fields(
        self,
        function_name: str,
        cpp_type: str,
        fields: list[dict],
        current: set[str],
        static: bool,
    ) -> list[str]:
        prefix = "static " if static else ""
        lines = [
            f"{prefix}void {function_name}(JsonObjectWriter& writer, const {cpp_type}& value) {{",
        ]
        if not fields:
            lines.append("    static_cast<void>(writer);")
            lines.append("    static_cast<void>(value);")
        for field in fields:
            name = field["name"]
            ident = cpp_identifier(name)
            nullable, inner = self.model.unwrap_nullable(field["schema"])
            if not field["required"]:
                lines.append(f"    if (value.{ident}.has_value()) {{")
                expr = self.encode_expr(inner, f"*value.{ident}", current)
                lines.append(f'        writer.set("{name}", {expr});')
                lines.append("    }")
            else:
                expr = self.encode_expr(field["schema"], f"value.{ident}", current)
                lines.append(f'    writer.set("{name}", {expr});')
        lines.append("}")
        return lines

    def emit_object_codec(
        self, name: str, schema: dict, current: set[str], cpp_type_name: str
    ) -> list[str]:
        required = set(schema.get("required", []))
        fields = [
            {
                "name": prop_name,
                "schema": prop_schema,
                "required": prop_name in required,
            }
            for prop_name, prop_schema in schema.get("properties", {}).items()
        ]
        keys = [f'"{field["name"]}"' for field in fields]
        lines = self.emit_object_decoder(
            f"decode{name}", cpp_type_name, fields, keys, current, static=False
        )
        lines.append("")
        lines.append(f"juce::var encode{name}(const {name}& value) {{")
        lines.append("    JsonObjectWriter writer;")
        for field in fields:
            prop_name = field["name"]
            ident = cpp_identifier(prop_name)
            nullable, inner = self.model.unwrap_nullable(field["schema"])
            if not field["required"]:
                lines.append(f"    if (value.{ident}.has_value()) {{")
                expr = self.encode_expr(inner, f"*value.{ident}", current)
                lines.append(f'        writer.set("{prop_name}", {expr});')
                lines.append("    }")
            else:
                expr = self.encode_expr(field["schema"], f"value.{ident}", current)
                lines.append(f'    writer.set("{prop_name}", {expr});')
        lines.append("    return writer.build();")
        lines.append("}")
        return lines

    def emit_tagged_union_codec(self, name: str, current: set[str]) -> list[str]:
        discriminator = self.discriminator_for(name)
        lines = [
            f"bool decode{name}(const juce::var& value, const juce::String& path, {name}& output,",
            "                       juce::String& error) {",
            '    if (!value.isObject()) return fail(error, path, "expected object");',
            "    const auto* const tagValue = objectProperty(value, "
            f'"{discriminator}");',
            f"    if (tagValue == nullptr) return fail(error, childPath(path, \"{discriminator}\"),"
            ' "missing required key");',
            f"    if (!tagValue->isString()) return fail(error, childPath(path, \"{discriminator}\"),"
            ' "expected string");',
            "    const auto tag = tagValue->toString();",
        ]
        for variant in self.model.variants[name]:
            tag = variant["tag"]
            type_name = variant["type_name"]
            lines.append(f'    if (tag == "{tag}") {{')
            lines.append(f"        {name}::{type_name} variant;")
            lines.append(
                f"        if (!decodeInline_{name}_{type_name}(value, path, variant, error))"
                " return false;"
            )
            lines.append("        output.value = std::move(variant);")
            lines.append("        return true;")
            lines.append("    }")
        lines.append(
            f'    return fail(error, childPath(path, "{discriminator}"),'
            ' "unknown value \\"" + tag + "\\"");'
        )
        lines.append("}")
        lines.append("")
        lines.append(f"juce::var encode{name}(const {name}& value) {{")
        lines.append("    return std::visit(Overloaded{")
        for variant in self.model.variants[name]:
            tag = variant["tag"]
            type_name = variant["type_name"]
            lines.append(
                f"        [](const {name}::{type_name}& variant) -> juce::var {{"
            )
            lines.append("            JsonObjectWriter writer;")
            lines.append(
                f'            writer.set("{discriminator}", juce::var("{tag}"));'
            )
            lines.append(
                f"            encodeInline_{name}_{type_name}(writer, variant);"
            )
            lines.append("            return writer.build();")
            lines.append("        },")
        lines.append("        }, value.value);")
        lines.append("}")
        return lines

    def emit_mixed_union_codec(self, name: str) -> list[str]:
        return [
            f"bool decode{name}(const juce::var& value, const juce::String& path, {name}& output,",
            "                       juce::String& error) {",
            "    if (value.isString()) {",
            "        const auto text = value.toString();",
            f'        if (text == "linear") {{ output.kind = {name}::Kind::linear; output.durationSeconds = 0.0; return true; }}',
            f'        if (text == "step") {{ output.kind = {name}::Kind::step; output.durationSeconds = 0.0; return true; }}',
            '        return fail(error, path, "unknown value \\"" + text + "\\"");',
            "    }",
            "    if (!value.isObject()) return fail(error, path, \"expected string or object\");",
            '    juce::var transition;',
            f'    if (!readRequiredField(value, "linearAmplitude", path, transition, error)) return false;',
            "    {",
            '        if (!transition.isObject()) return fail(error, childPath(path, "linearAmplitude"), "expected object");',
            '        juce::var duration;',
            '        if (!readRequiredField(transition, "durationSeconds", childPath(path, "linearAmplitude"), duration, error)) return false;',
            '        double seconds = 0.0;',
            '        if (!decodeDoubleValue(duration, childPath(childPath(path, "linearAmplitude"), "durationSeconds"), seconds, error)) return false;',
            f'        if (!finishObject(transition, childPath(path, "linearAmplitude"), {{"durationSeconds"}}, error)) return false;',
            f'        output.kind = {name}::Kind::linearAmplitude;',
            "        output.durationSeconds = seconds;",
            "    }",
            '    return finishObject(value, path, {"linearAmplitude"}, error);',
            "}",
            "",
            f"juce::var encode{name}(const {name}& value) {{",
            "    switch (value.kind) {",
            f'        case {name}::Kind::linear: return juce::var("linear");',
            f'        case {name}::Kind::step: return juce::var("step");',
            f"        case {name}::Kind::linearAmplitude: {{",
            "            JsonObjectWriter probe;",
            '            probe.set("durationSeconds", juce::var(value.durationSeconds));',
            "            JsonObjectWriter outer;",
            '            outer.set("linearAmplitude", probe.build());',
            "            return outer.build();",
            "        }",
            "    }",
            "    return juce::var();",
            "}",
        ]

    def emit_decode_value(
        self,
        schema: dict,
        value_expr: str,
        path_expr: str,
        target_expr: str,
        lines: list[str],
        current: set[str],
        uid: int,
        indent: str,
    ) -> None:
        nullable, inner = self.model.unwrap_nullable(schema)
        if nullable:
            lines.append(f"{indent}if ({value_expr}.isVoid()) {{")
            lines.append(f"{indent}    {target_expr}.reset();")
            lines.append(f"{indent}}} else {{")
            lines.append(f"{indent}    {target_expr}.emplace();")
            self.emit_decode_nonnull(
                inner,
                value_expr,
                path_expr,
                f"(*{target_expr})",
                lines,
                current,
                uid + 1,
                indent + "    ",
            )
            lines.append(f"{indent}}}")
            return
        self.emit_decode_nonnull(
            inner, value_expr, path_expr, target_expr, lines, current, uid, indent
        )

    def emit_decode_nonnull(
        self,
        schema: dict,
        value_expr: str,
        path_expr: str,
        target_expr: str,
        lines: list[str],
        current: set[str],
        uid: int,
        indent: str,
    ) -> None:
        if "$ref" in schema:
            ref = schema["$ref"].split("/")[-1]
            if self.model.kinds[ref] == "alias":
                self.emit_decode_nonnull(
                    self.model.defs[ref],
                    value_expr,
                    path_expr,
                    target_expr,
                    lines,
                    current,
                    uid,
                    indent,
                )
            else:
                lines.append(
                    f"{indent}if (!decode{ref}({value_expr}, {path_expr}, {target_expr},"
                    " error)) return false;"
                )
            return
        if self.model.is_json_value(schema):
            lines.append(f"{indent}{target_expr} = {value_expr};")
            return
        schema_type = schema.get("type")
        if schema_type == "string":
            lines.append(
                f"{indent}if (!decodeStringValue({value_expr}, {path_expr}, {target_expr},"
                " error)) return false;"
            )
            return
        if schema_type == "boolean":
            lines.append(
                f"{indent}if (!decodeBoolValue({value_expr}, {path_expr}, {target_expr},"
                " error)) return false;"
            )
            return
        if schema_type == "integer":
            fmt = schema.get("format")
            if fmt in {"uint8", "uint16", "uint32", "uint64"}:
                lines.append(
                    f"{indent}if (!decodeUnsignedValue({value_expr}, {path_expr}, {target_expr},"
                    " error)) return false;"
                )
            elif fmt in {"int8", "int16", "int32", "int64"}:
                lines.append(
                    f"{indent}if (!decodeSignedValue({value_expr}, {path_expr}, {target_expr},"
                    " error)) return false;"
                )
            else:
                raise ValueError(f"unsupported integer format in {schema}")
            return
        if schema_type == "number":
            if schema.get("format") == "float":
                lines.append(
                    f"{indent}if (!decodeFloatValue({value_expr}, {path_expr}, {target_expr},"
                    " error)) return false;"
                )
            else:
                lines.append(
                    f"{indent}if (!decodeDoubleValue({value_expr}, {path_expr}, {target_expr},"
                    " error)) return false;"
                )
            return
        if schema_type == "array":
            item = schema["items"]
            lines.append(
                f"{indent}if (!{value_expr}.isArray())"
                f' return fail(error, {path_expr}, "expected array");'
            )
            lines.append(f"{indent}{{")
            lines.append(f"{indent}    const auto& items{uid} = *{value_expr}.getArray();")
            lines.append(f"{indent}    {target_expr}.clear();")
            lines.append(f"{indent}    {target_expr}.resize(static_cast<std::size_t>(items{uid}.size()));")
            lines.append(
                f"{indent}    for (int index{uid} = 0; index{uid} < items{uid}.size();"
                f" ++index{uid}) {{"
            )
            item_target = f"{target_expr}[static_cast<std::size_t>(index{uid})]"
            self.emit_decode_value(
                item,
                f"items{uid}.getReference(index{uid})",
                f"elementPath({path_expr}, index{uid})",
                item_target,
                lines,
                current,
                uid + 1,
                indent + "        ",
            )
            lines.append(f"{indent}    }}")
            lines.append(f"{indent}}}")
            return
        raise ValueError(f"unsupported schema node in decoder: {schema}")

    def encode_expr(self, schema: dict, expr: str, current: set[str]) -> str:
        nullable, inner = self.model.unwrap_nullable(schema)
        if nullable:
            return (
                f"encodeOptional({expr}, [](const auto& item) -> juce::var {{"
                f" return {self.encode_expr_nonnull(inner, 'item', current)}; }})"
            )
        return self.encode_expr_nonnull(inner, expr, current)

    def encode_expr_nonnull(self, schema: dict, expr: str, current: set[str]) -> str:
        if "$ref" in schema:
            ref = schema["$ref"].split("/")[-1]
            if self.model.kinds[ref] == "alias":
                return self.encode_expr_nonnull(self.model.defs[ref], expr, current)
            return f"encode{ref}({expr})"
        if self.model.is_json_value(schema):
            return f"juce::var({expr})"
        schema_type = schema.get("type")
        if schema_type == "string":
            return f"juce::var({expr})"
        if schema_type == "boolean":
            return f"juce::var({expr})"
        if schema_type == "integer":
            return f"juce::var(static_cast<juce::int64>({expr}))"
        if schema_type == "number":
            if schema.get("format") == "float":
                return f"juce::var(static_cast<double>({expr}))"
            return f"juce::var({expr})"
        if schema_type == "array":
            item = schema["items"]
            body = self.encode_expr(item, "item", current)
            return (
                f"encodeArray({expr}, [](const auto& item) -> juce::var {{"
                f" return {body}; }})"
            )
        raise ValueError(f"unsupported schema node in encoder: {schema}")


def write_generated(output: Path, files: dict[str, str]) -> None:
    output.mkdir(parents=True, exist_ok=True)
    for name, content in sorted(files.items()):
        path = output / name
        normalized = content.replace("\r\n", "\n")
        if not normalized.endswith("\n"):
            normalized += "\n"
        if not path.exists() or path.read_text(encoding="utf-8") != normalized:
            path.write_bytes(normalized.encode("utf-8"))
    for stale in output.glob("*.gen.*"):
        if stale.name not in files:
            stale.unlink()


def format_generated(output: Path, names: list[str]) -> None:
    clang_format = shutil.which("clang-format")
    if clang_format is None:
        raise SystemExit("clang-format is required to format generated C++ code")
    style = ROOT / "native" / "audio-engine" / ".clang-format"
    subprocess.run(
        [clang_format, f"--style=file:{style}", "-i", *[str(output / name) for name in names]],
        check=True,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--schema", type=Path, default=DEFAULT_SCHEMA)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare freshly generated, formatted codecs with the committed files",
    )
    args = parser.parse_args()

    schema = json.loads(args.schema.read_text(encoding="utf-8"))
    model = SchemaModel(schema)
    files = CppGenerator(model).generate()
    names = sorted(files)
    if not args.check:
        write_generated(args.output, files)
        format_generated(args.output, names)
        return 0

    with tempfile.TemporaryDirectory() as directory:
        fresh = Path(directory)
        write_generated(fresh, files)
        format_generated(fresh, names)
        stale = sorted(
            path.name
            for path in args.output.glob("*.gen.*")
            if path.name not in files
        )
        differences = []
        for name in names:
            expected = (fresh / name).read_text(encoding="utf-8").replace("\r\n", "\n")
            committed = args.output / name
            if not committed.exists():
                differences.append(f"missing {name}")
            elif committed.read_text(encoding="utf-8").replace("\r\n", "\n") != expected:
                differences.append(f"stale {name}")
        for name in stale:
            differences.append(f"unexpected {name}")
        if differences:
            print("Generated C++ contracts are out of date:")
            for difference in differences:
                print(f"  {difference}")
            print("Run `npm run gen:contracts` to regenerate them.")
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
