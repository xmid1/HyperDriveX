package hyperdrive.conformance

import java.io.File

private data class Vector(
    val name: String,
    val messageType: Int,
    val requestId: Long,
    val sessionId: Long,
    val sequence: Long,
    val frame: ByteArray,
)

fun main(args: Array<String>) {
    val path = args.firstOrNull() ?: "../test_vectors/hdp_v1_vectors.json"
    val vectors = loadVectors(File(path))
    check(vectors.isNotEmpty()) { "vector file is empty" }

    for (vector in vectors) {
        val decoded = decodeFrame(vector.frame)
        require(decoded.messageType == vector.messageType) {
            "${vector.name}: message type mismatch"
        }
        require(decoded.requestId == vector.requestId) {
            "${vector.name}: request ID mismatch"
        }
        require(decoded.sessionId == vector.sessionId) {
            "${vector.name}: session ID mismatch"
        }
        require(decoded.sequence == vector.sequence) {
            "${vector.name}: sequence mismatch"
        }
        require(decoded.encode().contentEquals(vector.frame)) {
            "${vector.name}: re-encoded frame differs"
        }
    }

    verifyRejections(vectors.first().frame)
    println(
        "PASS: ${vectors.size} HDP v1 vectors decoded and re-encoded with the JVM CRC32C implementation",
    )
}

private fun loadVectors(file: File): List<Vector> {
    val root = Json.parse(file.readText()) as? Map<*, *>
        ?: throw HdpConformanceException("vector root must be a JSON object")
    val entries = root["vectors"] as? List<*>
        ?: throw HdpConformanceException("vector root must contain a vectors array")
    return entries.map { entry ->
        val vector = entry as? Map<*, *>
            ?: throw HdpConformanceException("vector entry must be an object")
        Vector(
            name = vector.string("name"),
            messageType = vector.integer("message_type").toInt(),
            requestId = vector.integer("request_id"),
            sessionId = vector.integer("session_id"),
            sequence = vector.integer("sequence"),
            frame = decodeHex(vector.string("frame_hex")),
        )
    }
}

private fun Map<*, *>.string(key: String): String =
    this[key] as? String ?: throw HdpConformanceException("missing string field $key")

private fun Map<*, *>.integer(key: String): Long =
    this[key] as? Long ?: throw HdpConformanceException("missing integer field $key")

private fun decodeHex(value: String): ByteArray {
    if (value.length % 2 != 0) {
        throw HdpConformanceException("frame_hex must have an even length")
    }
    return ByteArray(value.length / 2) { index ->
        value.substring(index * 2, index * 2 + 2).toIntOrNull(16)
            ?.toByte()
            ?: throw HdpConformanceException("frame_hex contains a non-hex character")
    }
}

private fun verifyRejections(frame: ByteArray) {
    expectRejected(frame.copyOf(frame.size - 1), "truncated frame")
    expectRejected(frame + byteArrayOf(0), "frame with trailing byte")
    expectRejected(
        frame.copyOf().also { it[8] = 0 },
        "frame with a bad header length",
    )
    expectRejected(
        frame.copyOf().also { it[frame.size - 1] = (it[frame.size - 1].toInt() xor 1).toByte() },
        "frame with a corrupted payload",
    )
    expectRejected(
        frame.copyOf().also { it[0] = 0 },
        "frame with a corrupted magic",
    )
}

private fun expectRejected(frame: ByteArray, description: String) {
    val rejected = try {
        decodeFrame(frame)
        false
    } catch (_: HdpConformanceException) {
        true
    }
    check(rejected) { "$description was accepted" }
}
