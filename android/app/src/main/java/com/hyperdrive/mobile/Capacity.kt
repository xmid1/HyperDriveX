package com.hyperdrive.mobile

import java.math.BigDecimal
import java.math.RoundingMode

enum class CapacityUnit(val label: String, val bytesPerUnit: Long) {
    MB("MB", 1024L * 1024L),
    GB("GB", 1024L * 1024L * 1024L),
    TB("TB", 1024L * 1024L * 1024L * 1024L),
}

data class CapacityResult(
    val blocks: Long? = null,
    val error: String? = null,
) {
    val isValid: Boolean
        get() = blocks != null
}

object Capacity {
    const val BLOCK_SIZE_BYTES = 4096L
    const val MIN_BYTES = 1024L * 1024L
    const val MAX_BLOCKS = 1L shl 32
    const val MAX_BYTES = MAX_BLOCKS * BLOCK_SIZE_BYTES

    fun parse(text: String, unit: CapacityUnit): CapacityResult {
        val normalized = text.trim().replace(',', '.')
        if (normalized.isEmpty()) {
            return CapacityResult(error = "Enter a storage size.")
        }
        val amount = normalized.toBigDecimalOrNull()
            ?: return CapacityResult(error = "Enter a number like 30 or 1.5.")
        if (amount <= BigDecimal.ZERO) {
            return CapacityResult(error = "Size must be greater than 0.")
        }
        val bytes = amount.multiply(BigDecimal.valueOf(unit.bytesPerUnit))
        if (bytes < BigDecimal.valueOf(MIN_BYTES)) {
            return CapacityResult(error = "Minimum size is 1 MB.")
        }
        if (bytes > BigDecimal.valueOf(MAX_BYTES)) {
            return CapacityResult(error = "Maximum size is 16 TB.")
        }
        val blocks = bytes
            .divide(BigDecimal.valueOf(BLOCK_SIZE_BYTES), 0, RoundingMode.DOWN)
            .longValueExact()
        if (blocks <= 0L) {
            return CapacityResult(error = "Minimum size is 1 MB.")
        }
        return CapacityResult(blocks = blocks)
    }
}
