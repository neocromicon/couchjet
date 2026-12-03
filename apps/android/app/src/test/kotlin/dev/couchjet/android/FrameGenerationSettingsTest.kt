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
