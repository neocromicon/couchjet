package dev.couchjet.android

import android.content.Context
import android.content.SharedPreferences

/** The most rows a console streams. A PS5 Pro refuses 1440p, so 1080 is the cap (as on the Apple apps). */
const val MAX_ROWS = 1080

/** The Picture setting. Automatic fits the picture to the screen. */
enum class Quality(val title: String) {
    Auto("Automatic"),
    Sharp("Sharpest"),
    Balanced("Balanced"),
    Light("Smoothest on slow Wi-Fi");

    /** Rows to ask for. Sharpest and Balanced both ask for the most and differ only in [highQuality]. */
    fun rows(fit: Int): Int = when (this) {
        Auto -> fit
        Sharp, Balanced -> MAX_ROWS
        Light -> 540
    }

    /** The engine's higher bitrate at 1080p. */
    val highQuality: Boolean get() = this == Sharp
}

/**
 * Smallest stream size that covers the 16:9 picture the screen shows, in pixels. Downscaling looks
 * better than upscaling. The picture is as large as fits, so a phone's long edge sets it.
 */
fun fitRows(widthPx: Int, heightPx: Int): Int {
    val long = maxOf(widthPx, heightPx)
    val short = minOf(widthPx, heightPx)
    val pictureWidth = minOf(long, short * 16 / 9)
    val pictureRows = pictureWidth * 9 / 16
    return listOf(540, 720, MAX_ROWS).firstOrNull { it >= pictureRows } ?: MAX_ROWS
}

/** What a stream asks the console for: the picture part of the engine config. */
data class Picture(val height: Int, val fps: Int, val hdr: Boolean, val highQuality: Boolean)

/** Stable native IDs, independent of the stream bitrate/size Quality setting. */
enum class FrameGenerationQuality(val id: Int, val title: String, val detail: String) {
    Original(0, "Original", "Reference algorithm"),
    Performance(1, "Performance", "Small reliability map; lowest additional cost"),
    Balanced(2, "Balanced", "Denser reliability map and fine edge detection"),
    PerformancePlus(4, "Performance+", "Mobile luma search and low-bandwidth reconstruction"),
    AdaptiveRGB(5, "Adaptive RGB", "Cached color patches with reference refinement; experimental"),
    AdaptiveSelect(6, "Adaptive Select", "Hierarchical color donors with difficult-region fallback; experimental"),
    Quality(3, "Quality", "Finest reliability map and refined inverse warping"),
}

enum class FrameGenerationDebug(val id: Int, val title: String) {
    Off(0, "Off"), Motion(1, "Motion vectors"), Confidence(2, "Confidence"),
    Edges(3, "Edges"), Occlusion(4, "Occlusion / disocclusion"), Fallback(5, "Adaptive fallback"),
}

/**
 * The app's settings, in the shared "couchjet" preferences. The button symbols live under the key
 * TouchControls already uses ([GLYPHS_KEY]), so the picker there and the one in Settings agree.
 * StreamActivity reads everything once, when a stream starts.
 */
class AppSettings(private val prefs: SharedPreferences, private val tv: Boolean = false) {
    var quality: Quality
        get() = Quality.entries.firstOrNull { it.name == prefs.getString(QUALITY, null) } ?: Quality.Auto
        set(v) = prefs.edit().putString(QUALITY, v.name).apply()

    /** 60 or 30. */
    var frameRate: Int
        get() = if (prefs.getInt(FRAME_RATE, 60) == 30) 30 else 60
        set(v) = prefs.edit().putInt(FRAME_RATE, if (v == 30) 30 else 60).apply()

    /** Only asked for when the screen shows HDR. Off until an HDR stream is proven on a phone. */
    var hdr: Boolean
        get() = prefs.getBoolean(HDR, false)
        set(v) = prefs.edit().putBoolean(HDR, v).apply()

    /** Shows a 30 fps game at 60 with made-up frames in between. Off by default: it adds delay. */
    var smootherMotion: Boolean
        get() = prefs.getBoolean(SMOOTHER_MOTION, false)
        set(v) = prefs.edit().putBoolean(SMOOTHER_MOTION, v).apply()

    var frameGenerationQuality: FrameGenerationQuality
        get() = FrameGenerationQuality.entries.firstOrNull { it.name == prefs.getString("framegen.quality", null) }
            ?: FrameGenerationQuality.Original
        set(v) = prefs.edit().putString("framegen.quality", v.name).apply()

    /** Bit mask: disocclusion, confidence, edges, adaptive reconstruction. */
    var stableSourceClock: Boolean
        get() = prefs.getBoolean("framegen.sourceClock", false)
        set(v) = prefs.edit().putBoolean("framegen.sourceClock", v).apply()
    var readerHandoff: Boolean
        get() = prefs.getBoolean("framegen.readerHandoff", false)
        set(v) = prefs.edit().putBoolean("framegen.readerHandoff", v).apply()
    var hybridRetirement: Boolean
        get() = prefs.getBoolean("framegen.hybridRetirement", false)
        set(v) = prefs.edit().putBoolean("framegen.hybridRetirement", v).apply()
    var fusedMobile: Boolean
        get() = prefs.getBoolean("framegen.fused", false)
        set(v) = prefs.edit().putBoolean("framegen.fused", v).apply()
    var experimentalFences: Boolean
        get() = prefs.getBoolean("framegen.fences", false)
        set(v) = prefs.edit().putBoolean("framegen.fences", v).apply()
    var detectorReduction: Boolean
        get() = prefs.getBoolean("framegen.reduce", false)
        set(v) = prefs.edit().putBoolean("framegen.reduce", v).apply()
    var invasiveProfiling: Boolean
        get() = prefs.getBoolean("framegen.invasive", false)
        set(v) = prefs.edit().putBoolean("framegen.invasive", v).apply()
    var frameGenerationAutoLoad: Boolean
        get() = prefs.getBoolean("framegen.autoLoad", false)
        set(v) = prefs.edit().putBoolean("framegen.autoLoad", v).apply()

    var frameGenerationProfiling: Boolean
        get() = prefs.getBoolean("framegen.profiling", false)
        set(v) = prefs.edit().putBoolean("framegen.profiling", v).apply()

    var frameGenerationFeatures: Int
        get() = prefs.getInt("framegen.features", 15) and 15
        set(v) = prefs.edit().putInt("framegen.features", v and 15).apply()

    var frameGenerationDebug: FrameGenerationDebug
        get() = FrameGenerationDebug.entries.firstOrNull { it.name == prefs.getString("framegen.debug", null) }
            ?: FrameGenerationDebug.Off
        set(v) = prefs.edit().putString("framegen.debug", v.name).apply()

    var frameGenerationConsistency: Float
        get() = prefs.getFloat("framegen.consistency", 1.5f).let { if (it.isFinite()) it.coerceIn(0.25f, 8f) else 1.5f }
        set(v) = prefs.edit().putFloat("framegen.consistency", if (v.isFinite()) v.coerceIn(0.25f, 8f) else 1.5f).apply()

    var frameGenerationResidual: Float
        get() = prefs.getFloat("framegen.residual", 0.12f).let { if (it.isFinite()) it.coerceIn(0.02f, 0.5f) else 0.12f }
        set(v) = prefs.edit().putFloat("framegen.residual", if (v.isFinite()) v.coerceIn(0.02f, 0.5f) else 0.12f).apply()

    var haptics: Boolean
        get() = prefs.getBoolean(HAPTICS, true)
        set(v) = prefs.edit().putBoolean(HAPTICS, v).apply()

    /** Always off on a TV: there is no touchscreen to put them on. */
    var touchControls: Boolean
        get() = !tv && prefs.getBoolean(TOUCH_CONTROLS, true)
        set(v) = prefs.edit().putBoolean(TOUCH_CONTROLS, v).apply()

    /** What each controller button sends in a game; saved under [ButtonMap.PREFIX]. */
    var buttonMap: ButtonMap
        get() = ButtonMap.load(prefs)
        set(v) = v.save(prefs)

    var glyphs: Glyphs
        get() = if (prefs.getString(GLYPHS_KEY, null) == Glyphs.Xbox.name) Glyphs.Xbox else Glyphs.PlayStation
        set(v) = prefs.edit().putString(GLYPHS_KEY, v.name).apply()

    /** Game volume, 0..1. */
    var volume: Float
        get() = prefs.getFloat(VOLUME, 1f).takeUnless { it.isNaN() }?.coerceIn(0f, 1f) ?: 1f
        set(v) = prefs.edit().putFloat(VOLUME, v.coerceIn(0f, 1f)).apply()

    var muted: Boolean
        get() = prefs.getBoolean(MUTED, false)
        set(v) = prefs.edit().putBoolean(MUTED, v).apply()

    var updateMode: UpdateMode
        get() = UpdateMode.entries.firstOrNull { it.name == prefs.getString(UPDATE_MODE, null) } ?: UpdateMode.Ask
        set(v) = prefs.edit().putString(UPDATE_MODE, v.name).apply()

    /** When the update feed was last read, in ms since 1970. */
    var lastUpdateCheck: Long
        get() = prefs.getLong(UPDATE_CHECKED, 0)
        set(v) = prefs.edit().putLong(UPDATE_CHECKED, v).apply()

    /** The newest version code the person said Not now to; the prompt waits for a newer one. */
    var skippedUpdate: Long
        get() = prefs.getLong(UPDATE_SKIPPED, 0)
        set(v) = prefs.edit().putLong(UPDATE_SKIPPED, v).apply()

    /** The anonymous install count (Count.kt). On unless turned off. */
    var countInstall: Boolean
        get() = prefs.getBoolean(COUNT_INSTALL, true)
        set(v) = prefs.edit().putBoolean(COUNT_INSTALL, v).apply()

    /**
     * [fit] is [fitRows] for this screen; [displayHdr] is whether it can show HDR.
     * TODO: Apple also requires a PS5 for HDR; gate on the console model once the library
     * (b5's Library.kt) knows it.
     */
    fun picture(fit: Int, displayHdr: Boolean) =
        Picture(quality.rows(fit), frameRate, hdr && displayHdr, quality.highQuality)

    companion object {
        private const val QUALITY = "picture.quality"
        private const val FRAME_RATE = "picture.frameRate"
        private const val HDR = "picture.hdr"
        private const val SMOOTHER_MOTION = "picture.smootherMotion"
        private const val HAPTICS = "controls.haptics"
        private const val TOUCH_CONTROLS = "controls.touch"
        private const val VOLUME = "sound.volume"
        private const val MUTED = "sound.muted"
        private const val UPDATE_MODE = "updates.mode"
        private const val UPDATE_CHECKED = "updates.checked"
        private const val UPDATE_SKIPPED = "updates.skipped"
        internal const val COUNT_INSTALL = "privacy.countInstall"

        fun of(context: Context) = AppSettings(context.getSharedPreferences(PREFS, Context.MODE_PRIVATE), context.isTv)
    }
}
