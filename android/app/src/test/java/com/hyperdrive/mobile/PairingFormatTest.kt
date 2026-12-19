package com.hyperdrive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PairingFormatTest {
    @Test
    fun formatsFingerprintsAsColonSeparatedHex() {
        val bytes = ByteArray(32) { index -> index.toByte() }
        val formatted = PairingStore.formatFingerprints(bytes)
        assertEquals(1, formatted.size)
        assertEquals(
            "0001:0203:0405:0607:0809:0A0B:0C0D:0E0F:" +
                "1011:1213:1415:1617:1819:1A1B:1C1D:1E1F",
            formatted.single(),
        )
    }

    @Test
    fun rejectsMalformedFingerprintLists() {
        assertTrue(PairingStore.formatFingerprints(ByteArray(31)).isEmpty())
        assertEquals(2, PairingStore.formatFingerprints(ByteArray(64)).size)
    }
}
