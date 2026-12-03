package dev.couchjet.android

/** Pure safety policy shared by the device watchdog and its tests. */
data class BenchmarkSpec(
    val name: String,
    val profile: FrameGenerationQuality = FrameGenerationQuality.AdaptiveSelect,
    val reader: Boolean = false,
    val clock: Boolean = false,
    val fences: Boolean = false,
    val hybrid: Boolean = false,
    val warmSeconds: Int = 30,
    val seconds: Int = 60,
    val stickX: Float = 0.5f,
) {
    // Include the bounded connection/scene gate, not only the camera interval.
    // At the long-run cap, 70 samples/s also cover the <=120 s pre-motion gate at <=60 fps.
    val captureSeconds: Int get() = (warmSeconds + seconds + 180).coerceAtMost(960)
    init {
        require(name.matches(Regex("[A-Za-z0-9_-]{1,48}")))
        require(warmSeconds in 0..60 && seconds in 1..900)
        require(stickX.isFinite() && stickX in -1f..1f)
        require(!hybrid || fences)
    }
}

class BenchmarkLease(val spec: BenchmarkSpec, nowMs: Long) {
    var renewedAt = nowMs; private set
    var begunAt: Long? = null; private set
    var released = false; private set
    fun renew(nowMs: Long) { check(!released); renewedAt = nowMs }
    fun begin(nowMs: Long) { check(!expired(nowMs) && begunAt == null); begunAt = nowMs }
    fun expired(nowMs: Long) = released || nowMs - renewedAt >= 15_000
    fun measurementStartMs() = begunAt?.plus(spec.warmSeconds * 1000L)
    fun complete(nowMs: Long) = measurementStartMs()?.let { nowMs >= it + spec.seconds * 1000L } ?: false
    fun axis(nowMs: Long) = if (begunAt != null && !expired(nowMs) && !complete(nowMs)) spec.stickX else 0f
    fun release() { released = true }
}

object BenchmarkAccess {
    fun allowed(buildEnabled: Boolean, uid: Int) = buildEnabled && uid == 2000
}
