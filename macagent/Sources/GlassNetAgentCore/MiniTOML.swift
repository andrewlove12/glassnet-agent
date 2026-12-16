import Foundation

public enum TOMLValue: Equatable, Sendable {
    case string(String)
    case bool(Bool)
    case int(Int)
    case array([TOMLValue])
}

/// A small TOML subset: top-level `key = value` pairs with string, boolean, integer and array values (arrays may span
/// lines). Tables and floats are rejected. config.toml only holds flat settings, so this keeps the agent free of a
/// TOML dependency while reading the files the Rust agent writes.
public enum MiniTOML {
    public static func parse(_ text: String) throws -> [String: TOMLValue] {
        var parser = Parser(chars: Array(text))
        return try parser.parseDocument()
    }

    public static func render(_ pairs: [(String, TOMLValue)]) -> String {
        pairs.map { "\($0.0) = \(renderValue($0.1))" }.joined(separator: "\n") + "\n"
    }

    static func renderValue(_ value: TOMLValue) -> String {
        switch value {
        case .string(let s): return quoted(s)
        case .bool(let b): return b ? "true" : "false"
        case .int(let i): return String(i)
        case .array(let items): return "[" + items.map { renderValue($0) }.joined(separator: ", ") + "]"
        }
    }

    static func quoted(_ s: String) -> String {
        var out = "\""
        for scalar in s.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            default:
                if scalar.value < 0x20 || scalar.value == 0x7f {
                    out += String(format: "\\u%04X", scalar.value)
                } else {
                    out.unicodeScalars.append(scalar)
                }
            }
        }
        return out + "\""
    }

    private struct Parser {
        let chars: [Character]
        var i = 0

        init(chars: [Character]) { self.chars = chars }

        mutating func parseDocument() throws -> [String: TOMLValue] {
            var out: [String: TOMLValue] = [:]
            while true {
                skipBlank()
                guard i < chars.count else { break }
                if chars[i] == "[" { throw AgentError("config: tables are not supported") }
                let key = try parseKey()
                skipSpaces()
                guard i < chars.count, chars[i] == "=" else { throw AgentError("config: expected = after \(key)") }
                i += 1
                skipSpaces()
                let value = try parseValue()
                if out[key] != nil { throw AgentError("config: duplicate key \(key)") }
                out[key] = value
                skipSpaces()
                if i < chars.count, chars[i] == "#" { skipToEndOfLine() }
                if i < chars.count, !chars[i].isNewline {
                    throw AgentError("config: unexpected text after \(key)")
                }
            }
            return out
        }

        mutating func skipBlank() {
            while i < chars.count {
                let c = chars[i]
                if c == " " || c == "\t" || c.isNewline {
                    i += 1
                } else if c == "#" {
                    skipToEndOfLine()
                } else {
                    break
                }
            }
        }

        mutating func skipSpaces() {
            while i < chars.count, chars[i] == " " || chars[i] == "\t" { i += 1 }
        }

        mutating func skipToEndOfLine() {
            while i < chars.count, !chars[i].isNewline { i += 1 }
        }

        mutating func parseKey() throws -> String {
            guard i < chars.count else { throw AgentError("config: missing key") }
            if chars[i] == "\"" { return try parseBasicString() }
            var key = ""
            while i < chars.count, chars[i].isASCII, chars[i].isLetter || chars[i].isNumber || chars[i] == "_" || chars[i] == "-" {
                key.append(chars[i])
                i += 1
            }
            guard !key.isEmpty else { throw AgentError("config: invalid key") }
            return key
        }

        mutating func parseValue() throws -> TOMLValue {
            guard i < chars.count else { throw AgentError("config: missing value") }
            let c = chars[i]
            switch c {
            case "\"": return .string(try parseBasicString())
            case "'": return .string(try parseLiteralString())
            case "[": return try parseArray()
            case "t", "f":
                if matchWord("true") { return .bool(true) }
                if matchWord("false") { return .bool(false) }
                throw AgentError("config: invalid value")
            default:
                if c == "-" || c == "+" || (c.isASCII && c.isNumber) { return try parseInteger() }
                throw AgentError("config: unsupported value")
            }
        }

        mutating func matchWord(_ word: String) -> Bool {
            let w = Array(word)
            guard i + w.count <= chars.count, Array(chars[i..<(i + w.count)]) == w else { return false }
            i += w.count
            return true
        }

        mutating func parseInteger() throws -> TOMLValue {
            var raw = ""
            while i < chars.count, chars[i] == "+" || chars[i] == "-" || chars[i] == "_" || (chars[i].isASCII && chars[i].isNumber) {
                raw.append(chars[i])
                i += 1
            }
            guard let value = Int(raw.replacingOccurrences(of: "_", with: "")) else {
                throw AgentError("config: invalid integer")
            }
            return .int(value)
        }

        mutating func parseBasicString() throws -> String {
            i += 1
            var out = ""
            while i < chars.count {
                let c = chars[i]
                i += 1
                if c == "\"" { return out }
                if c.isNewline { throw AgentError("config: newline in string") }
                if Parser.isControl(c) { throw AgentError("config: control character in string") }
                guard c == "\\" else {
                    out.append(c)
                    continue
                }
                guard i < chars.count else { throw AgentError("config: unterminated string") }
                let e = chars[i]
                i += 1
                switch e {
                case "b": out += "\u{08}"
                case "t": out += "\t"
                case "n": out += "\n"
                case "f": out += "\u{0C}"
                case "r": out += "\r"
                case "\"": out += "\""
                case "\\": out += "\\"
                case "u", "U":
                    let n = e == "u" ? 4 : 8
                    guard i + n <= chars.count, let code = UInt32(String(chars[i..<(i + n)]), radix: 16),
                          let scalar = Unicode.Scalar(code) else {
                        throw AgentError("config: bad unicode escape")
                    }
                    out.unicodeScalars.append(scalar)
                    i += n
                default:
                    throw AgentError("config: bad escape in string")
                }
            }
            throw AgentError("config: unterminated string")
        }

        mutating func parseLiteralString() throws -> String {
            i += 1
            var out = ""
            while i < chars.count {
                let c = chars[i]
                i += 1
                if c == "'" { return out }
                if c.isNewline { throw AgentError("config: newline in string") }
                if Parser.isControl(c) { throw AgentError("config: control character in string") }
                out.append(c)
            }
            throw AgentError("config: unterminated string")
        }

        /// TOML forbids control characters in strings except tab (and DEL). NUL and friends are refused.
        static func isControl(_ c: Character) -> Bool {
            guard let v = c.unicodeScalars.first?.value else { return false }
            return (v < 0x20 && c != "\t") || v == 0x7F
        }

        mutating func parseArray() throws -> TOMLValue {
            i += 1
            var items: [TOMLValue] = []
            while true {
                skipBlank()
                guard i < chars.count else { throw AgentError("config: unterminated array") }
                if chars[i] == "]" {
                    i += 1
                    return .array(items)
                }
                items.append(try parseValue())
                skipBlank()
                guard i < chars.count else { throw AgentError("config: unterminated array") }
                if chars[i] == "," {
                    i += 1
                } else if chars[i] == "]" {
                    i += 1
                    return .array(items)
                } else {
                    throw AgentError("config: expected , or ] in array")
                }
            }
        }
    }
}
