package hyperdrive.conformance

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.zip.CRC32C

class HdpConformanceException(message: String) : Exception(message)

const val HDP_HEADER_LEN = 64
const val HDP_MAX_PAYLOAD_LEN = 4 * 1024 * 1024

private const val FLAG_REQUEST = 0x0001
private const val FLAG_RESPONSE = 0x0002
private const val FLAG_RETRANSMIT = 0x0004
private const val FLAG_URGENT = 0x0008
private const val FLAG_PARTIAL = 0x0010
private const val ALLOWED_FLAGS =
    FLAG_REQUEST or FLAG_RESPONSE or FLAG_RETRANSMIT or FLAG_URGENT or FLAG_PARTIAL

private val REQUEST_TYPES = setOf(
    0x01, 0x04, 0x05, 0x10, 0x12, 0x20, 0x22, 0x24, 0x30, 0x40, 0x52, 0x60, 0x62, 0x70,
)
private val RESPONSE_TYPES = setOf(
    0x02, 0x03, 0x06, 0x11, 0x13, 0x21, 0x23, 0x25, 0x31, 0x41, 0x53, 0x61, 0x63, 0x71, 0x72,
)
private val EITHER_TYPES = setOf(0x50, 0x7f)

data class HdpFrame(
    val messageType: Int,
    val flags: Int,
    val requestId: Long,
    val sessionId: Long,
    val sequence: Long,
    val payload: ByteArray,
) {
    fun encode(): ByteArray {
        val output = ByteArray(HDP_HEADER_LEN + payload.size)
        "HDPX".toByteArray(Charsets.US_ASCII).copyInto(output, 0)
        output[4] = 1
        output[5] = messageType.toByte()
        val buffer = ByteBuffer.wrap(output).order(ByteOrder.LITTLE_ENDIAN)
        buffer.putShort(6, flags.toShort())
        buffer.putShort(8, HDP_HEADER_LEN.toShort())
        buffer.putInt(12, payload.size)
        buffer.putLong(16, requestId)
        buffer.putLong(24, sessionId)
        buffer.putLong(32, sequence)
        buffer.putInt(40, crc32c(payload))
        payload.copyInto(output, HDP_HEADER_LEN)
        buffer.putInt(44, crc32c(output.copyOfRange(0, HDP_HEADER_LEN)))
        return output
    }
}

fun decodeFrame(bytes: ByteArray): HdpFrame {
    if (bytes.size < HDP_HEADER_LEN) {
        fail("frame is shorter than the 64-byte header")
    }
    if (!bytes.copyOfRange(0, 4).contentEquals("HDPX".toByteArray(Charsets.US_ASCII))) {
        fail("bad magic")
    }
    if (bytes[4].toInt() != 1) {
        fail("unsupported version ${bytes[4].toInt() and 0xff}")
    }
    val messageType = bytes[5].toInt() and 0xff
    val direction = when (messageType) {
        in REQUEST_TYPES -> FLAG_REQUEST
        in RESPONSE_TYPES -> FLAG_RESPONSE
        in EITHER_TYPES -> 0
        else -> fail("unknown message type 0x${messageType.toString(16)}")
    }
    val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
    val flags = buffer.getShort(6).toInt() and 0xffff
    if (flags and ALLOWED_FLAGS.inv() != 0) {
        fail("unknown flags 0x${flags.toString(16)}")
    }
    if (((flags and FLAG_REQUEST) != 0) == ((flags and FLAG_RESPONSE) != 0)) {
        fail("exactly one of REQUEST or RESPONSE must be set")
    }
    if (flags and (FLAG_RETRANSMIT or FLAG_URGENT) != 0 && flags and FLAG_REQUEST == 0) {
        fail("RETRANSMIT and URGENT are only valid on requests")
    }
    if (direction == FLAG_REQUEST && flags and FLAG_REQUEST == 0) {
        fail("message type requires a request frame")
    }
    if (direction == FLAG_RESPONSE && flags and FLAG_RESPONSE == 0) {
        fail("message type requires a response frame")
    }
    if ((buffer.getShort(8).toInt() and 0xffff) != HDP_HEADER_LEN) {
        fail("bad header length")
    }
    if ((buffer.getShort(10).toInt() and 0xffff) != 0) {
        fail("nonzero reserved header bytes")
    }
    for (index in 48 until HDP_HEADER_LEN) {
        if (bytes[index].toInt() != 0) {
            fail("nonzero reserved header bytes")
        }
    }
    val payloadLength = buffer.getInt(12)
    if (payloadLength < 0 || payloadLength > HDP_MAX_PAYLOAD_LEN) {
        fail("payload length is outside the HDP v1 limit")
    }
    if (bytes.size != HDP_HEADER_LEN + payloadLength) {
        fail("frame length does not match payload length")
    }
    val storedHeaderCrc = buffer.getInt(44)
    val headerForCrc = bytes.copyOfRange(0, HDP_HEADER_LEN)
    ByteBuffer.wrap(headerForCrc).order(ByteOrder.LITTLE_ENDIAN).putInt(44, 0)
    if (storedHeaderCrc != crc32c(headerForCrc)) {
        fail("header CRC32C mismatch")
    }
    val payload = bytes.copyOfRange(HDP_HEADER_LEN, bytes.size)
    val storedPayloadCrc = buffer.getInt(40)
    if (storedPayloadCrc != crc32c(payload)) {
        fail("payload CRC32C mismatch")
    }
    return HdpFrame(
        messageType = messageType,
        flags = flags,
        requestId = buffer.getLong(16),
        sessionId = buffer.getLong(24),
        sequence = buffer.getLong(32),
        payload = payload,
    )
}

fun crc32c(bytes: ByteArray): Int {
    val crc = CRC32C()
    crc.update(bytes)
    return crc.value.toInt()
}

private fun fail(message: String): Nothing = throw HdpConformanceException(message)
