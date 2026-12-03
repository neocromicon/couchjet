package dev.couchjet.android

import org.junit.Assert.*
import org.junit.Test

class FrameGenerationSettingsTest {
    @Test fun `default preserves Original and enables all features for opt in`() {
        val settings = AppSettings(MemoryPrefs())
        assertEquals(FrameGenerationQuality.Original, settings.frameGenerationQuality)
        assertEquals(15, settings.frameGenerationFeatures)
        assertEquals(FrameGenerationDebug.Off, settings.frameGenerationDebug)
    }

    @Test fun `quality and independent switches survive reopening settings`() {
        val prefs = MemoryPrefs()
        val settings = AppSettings(prefs)
        FrameGenerationQuality.entries.forEach { profile ->
            settings.frameGenerationQuality = profile
            assertEquals(profile, AppSettings(prefs).frameGenerationQuality)
        }
        for (bit in listOf(1, 2, 4, 8)) {
            settings.frameGenerationFeatures = 15 xor bit
            assertEquals(15 xor bit, AppSettings(prefs).frameGenerationFeatures)
        }
        settings.frameGenerationFeatures = -1
        assertEquals(15, settings.frameGenerationFeatures)
        FrameGenerationDebug.entries.forEach { view ->
            settings.frameGenerationDebug = view
            assertEquals(view, AppSettings(prefs).frameGenerationDebug)
        }
    }

    @Test fun `pipeline experiments default off and survive reopening`() {
        val prefs = MemoryPrefs()
        val settings = AppSettings(prefs)
        assertFalse(settings.experimentalFences)
        assertFalse(settings.detectorReduction)
        assertFalse(settings.invasiveProfiling)
        assertFalse(settings.fusedMobile)
        settings.experimentalFences = true
        settings.detectorReduction = true
        settings.invasiveProfiling = true
        settings.fusedMobile = true
        settings.frameGenerationQuality = FrameGenerationQuality.Original
        val reopened = AppSettings(prefs)
        assertTrue(reopened.experimentalFences)
        assertTrue(reopened.detectorReduction)
        assertTrue(reopened.invasiveProfiling)
        assertTrue(reopened.fusedMobile)
    }

    @Test fun `round four is opt in and preserves existing stored profile`() {
        val prefs = MemoryPrefs()
        val settings = AppSettings(prefs)
        settings.frameGenerationQuality = FrameGenerationQuality.PerformancePlus
        assertFalse(settings.stableSourceClock)
        assertFalse(settings.readerHandoff)
        assertFalse(settings.hybridRetirement)
        settings.stableSourceClock = true
        settings.readerHandoff = true
        settings.hybridRetirement = true
        val reopened = AppSettings(prefs)
        assertEquals(FrameGenerationQuality.PerformancePlus, reopened.frameGenerationQuality)
        assertTrue(reopened.stableSourceClock)
        assertTrue(reopened.readerHandoff)
        assertTrue(reopened.hybridRetirement)
        settings.frameGenerationQuality = FrameGenerationQuality.AdaptiveRGB
        assertEquals(FrameGenerationQuality.AdaptiveRGB, AppSettings(prefs).frameGenerationQuality)
    }

    @Test fun `invalid tuning values cannot reach native shaders`() {
        val settings = AppSettings(MemoryPrefs())
        settings.frameGenerationConsistency = Float.NaN
        settings.frameGenerationResidual = Float.POSITIVE_INFINITY
        assertEquals(1.5f, settings.frameGenerationConsistency, 0f)
        assertEquals(0.12f, settings.frameGenerationResidual, 0f)
        settings.frameGenerationConsistency = -20f
        settings.frameGenerationResidual = 20f
        assertEquals(0.25f, settings.frameGenerationConsistency, 0f)
        assertEquals(0.5f, settings.frameGenerationResidual, 0f)
    }
}
