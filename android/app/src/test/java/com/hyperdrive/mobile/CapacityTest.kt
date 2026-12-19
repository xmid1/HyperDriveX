package com.hyperdrive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CapacityTest {
    @Test
    fun acceptsArbitraryGigabyteSizes() {
        assertEquals(7_864_320L, Capacity.parse("30", CapacityUnit.GB).blocks)
        assertEquals(2_621_440L, Capacity.parse("10", CapacityUnit.GB).blocks)
        assertEquals(1_048_576L, Capacity.parse("4", CapacityUnit.GB).blocks)
    }

    @Test
    fun supportsMegabyteGigabyteTerabyteUnitsAndDecimals() {
        assertEquals(256L, Capacity.parse("1", CapacityUnit.MB).blocks)
        assertEquals(393_216L, Capacity.parse("1.5", CapacityUnit.GB).blocks)
        assertEquals(393_216L, Capacity.parse("1,5", CapacityUnit.GB).blocks)
        assertEquals(268_435_456L, Capacity.parse("1", CapacityUnit.TB).blocks)
    }

    @Test
    fun acceptsTheMaximumSupportedCapacity() {
        val result = Capacity.parse("16", CapacityUnit.TB)
        assertTrue(result.isValid)
        assertEquals(Capacity.MAX_BLOCKS, result.blocks)
        assertNull(result.error)
    }

    @Test
    fun rejectsInvalidValues() {
        listOf("", " ", "abc", "1.2.3").forEach { value ->
            assertFalse("$value should be rejected", Capacity.parse(value, CapacityUnit.GB).isValid)
        }
        assertFalse(Capacity.parse("0", CapacityUnit.GB).isValid)
        assertFalse(Capacity.parse("-5", CapacityUnit.GB).isValid)
    }

    @Test
    fun rejectsValuesOutsideSupportedRange() {
        assertFalse(Capacity.parse("0.5", CapacityUnit.MB).isValid)
        assertFalse(Capacity.parse("0.0005", CapacityUnit.GB).isValid)
        assertEquals("Minimum size is 1 MB.", Capacity.parse("0.5", CapacityUnit.MB).error)
        assertTrue(Capacity.parse("1", CapacityUnit.MB).isValid)
        assertEquals("Maximum size is 16 TB.", Capacity.parse("17", CapacityUnit.TB).error)
    }
}
