package hyperdrive.conformance

class JsonParseException(message: String) : Exception(message)

object Json {
    fun parse(text: String): Any? = Parser(text).parseDocument()

    private class Parser(private val text: String) {
        private var position = 0

        fun parseDocument(): Any? {
            val value = parseValue()
            skipWhitespace()
            if (position != text.length) {
                fail("trailing characters")
            }
            return value
        }

        private fun parseValue(): Any? {
            skipWhitespace()
            if (position >= text.length) {
                fail("unexpected end of input")
            }
            return when (text[position]) {
                '{' -> parseObject()
                '[' -> parseArray()
                '"' -> parseString()
                't' -> parseLiteral("true", true)
                'f' -> parseLiteral("false", false)
                'n' -> parseLiteral("null", null)
                '-', in '0'..'9' -> parseNumber()
                else -> fail("unexpected character '${text[position]}'")
            }
        }

        private fun parseObject(): Map<String, Any?> {
            expect('{')
            val values = LinkedHashMap<String, Any?>()
            skipWhitespace()
            if (consume('}')) {
                return values
            }
            while (true) {
                skipWhitespace()
                val key = parseString()
                skipWhitespace()
                expect(':')
                values[key] = parseValue()
                skipWhitespace()
                if (consume('}')) {
                    return values
                }
                expect(',')
            }
        }

        private fun parseArray(): List<Any?> {
            expect('[')
            val values = ArrayList<Any?>()
            skipWhitespace()
            if (consume(']')) {
                return values
            }
            while (true) {
                values.add(parseValue())
                skipWhitespace()
                if (consume(']')) {
                    return values
                }
                expect(',')
            }
        }

        private fun parseString(): String {
            expect('"')
            val value = StringBuilder()
            while (position < text.length) {
                when (val character = text[position++]) {
                    '"' -> return value.toString()
                    '\\' -> {
                        if (position >= text.length) {
                            fail("unterminated escape")
                        }
                        when (val escaped = text[position++]) {
                            '"' -> value.append('"')
                            '\\' -> value.append('\\')
                            '/' -> value.append('/')
                            'b' -> value.append('\b')
                            'f' -> value.append('\u000c')
                            'n' -> value.append('\n')
                            'r' -> value.append('\r')
                            't' -> value.append('\t')
                            'u' -> {
                                if (position + 4 > text.length) {
                                    fail("truncated unicode escape")
                                }
                                val code = text.substring(position, position + 4).toIntOrNull(16)
                                    ?: fail("invalid unicode escape")
                                value.append(code.toChar())
                                position += 4
                            }
                            else -> fail("invalid escape '\\$escaped'")
                        }
                    }
                    else -> {
                        if (character.code < 0x20) {
                            fail("control character in string")
                        }
                        value.append(character)
                    }
                }
            }
            fail("unterminated string")
        }

        private fun parseNumber(): Long {
            val start = position
            if (peek() == '-') {
                position++
            }
            if (peek() == '0') {
                position++
            } else {
                requireDigits()
            }
            if (peek() == '.') {
                position++
                requireDigits()
            }
            if (peek() == 'e' || peek() == 'E') {
                position++
                if (peek() == '+' || peek() == '-') {
                    position++
                }
                requireDigits()
            }
            val raw = text.substring(start, position)
            return raw.toLongOrNull() ?: fail("expected an integer, found '$raw'")
        }

        private fun requireDigits() {
            val start = position
            while (peek()?.isDigit() == true) {
                position++
            }
            if (start == position) {
                fail("expected a digit")
            }
        }

        private fun parseLiteral(literal: String, value: Any?): Any? {
            if (!text.startsWith(literal, position)) {
                fail("expected '$literal'")
            }
            position += literal.length
            return value
        }

        private fun skipWhitespace() {
            while (peek() == ' ' || peek() == '\n' || peek() == '\r' || peek() == '\t') {
                position++
            }
        }

        private fun expect(character: Char) {
            if (!consume(character)) {
                fail("expected '$character'")
            }
        }

        private fun consume(character: Char): Boolean {
            if (peek() == character) {
                position++
                return true
            }
            return false
        }

        private fun peek(): Char? = text.getOrNull(position)

        private fun fail(message: String): Nothing {
            throw JsonParseException("$message at byte $position")
        }
    }
}
