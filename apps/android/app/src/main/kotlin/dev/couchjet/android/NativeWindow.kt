package dev.couchjet.android

import android.content.Context

object NativeWindow {
    init { System.loadLibrary("rp_ffi") }
    /** ANativeWindow* for the surface (0 if invalid); EngineStream.start takes it over. */
    external fun fromSurface(surface: android.view.Surface): Long
    /** Hands the engine the application context (haptics lookup). Call once before EngineStream.start. */
    external fun init(context: Context)
    /** Smoother motion for streams started after this call: a made-up frame between real ones while the game runs at 30. */
    external fun smootherMotion(on: Boolean)
    /** Quality settings are snapshotted for the next stream; IDs are stable enum IDs. */
    external fun frameGenerationQuality(profile: Int, features: Int, debug: Int, consistency: Float, residual: Float)
    external fun frameGenerationResearch(clock: Boolean, handoff: Boolean, hybrid: Boolean)
    external fun frameGenerationPipeline(fences: Boolean, reduce: Boolean, invasive: Boolean, fuse: Boolean)
    external fun frameGenerationAutoLoad(on: Boolean)
    external fun frameGenerationProfiling(on: Boolean)
    external fun benchmarkStart(seconds: Int)
    external fun benchmarkStop()
    external fun benchmarkRelease()
    external fun benchmarkFailed(): Boolean
    external fun benchmarkData(): String
    external fun frameGenerationReport(): String
    /** Releases a window that never reached EngineStream.start. */
    external fun release(window: Long)
}
