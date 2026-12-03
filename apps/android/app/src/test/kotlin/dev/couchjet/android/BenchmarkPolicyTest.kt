package dev.couchjet.android
import org.junit.Assert.*
import org.junit.Test
class BenchmarkPolicyTest {
 @Test fun `capture includes the scene gate within a finite allocation`() {
  assertEquals(270,BenchmarkSpec("regular").captureSeconds)
  assertEquals(960,BenchmarkSpec("long",warmSeconds=60,seconds=900).captureSeconds)
  assertTrue(BenchmarkSpec("regular").captureSeconds*70 >= (120+30+60)*60)
  assertTrue(BenchmarkSpec("long",warmSeconds=60,seconds=900).captureSeconds*70 >= (120+60+900)*60)
 }
 @Test fun `only explicit build and shell can operate benchmark`() {
  assertTrue(BenchmarkAccess.allowed(true,2000))
  for(uid in listOf(0,1000,10001,12345)) assertFalse(BenchmarkAccess.allowed(true,uid))
  assertFalse(BenchmarkAccess.allowed(false,2000))
 }
 @Test fun `inputs stay neutral before start after expiry and after completion`() {
  val lease=BenchmarkLease(BenchmarkSpec("test",warmSeconds=1,seconds=2),0)
  assertEquals(0f,lease.axis(0),0f);lease.begin(100)
  assertEquals(.5f,lease.axis(200),0f)
  assertEquals(1100L,lease.measurementStartMs())
  assertEquals(0f,lease.axis(3100),0f)
  lease.release();assertEquals(0f,lease.axis(400),0f)
  val expired=BenchmarkLease(BenchmarkSpec("timeout"),0);expired.begin(1)
  assertEquals(0f,expired.axis(15_000),0f)
 }
 @Test fun `invalid motion and unbounded durations are rejected`() {
  for(x in listOf(Float.NaN,Float.POSITIVE_INFINITY,1.1f)) assertThrows(IllegalArgumentException::class.java){BenchmarkSpec("test",stickX=x)}
  assertThrows(IllegalArgumentException::class.java){BenchmarkSpec("test",seconds=901)}
  assertThrows(IllegalArgumentException::class.java){BenchmarkSpec("test",hybrid=true)}
 }
 @Test fun `benchmark pad uses regular axes and never buttons or vertical input`() {
  val pad=PadState{};pad.hold(Long.MIN_VALUE,left=StickValue.Centre,right=StickValue(.5f,0f))
  val c=pad.toController();assertEquals(0u,c.buttons);assertEquals(0,c.leftX.toInt());assertEquals(0,c.leftY.toInt());assertEquals(0,c.rightY.toInt());assertEquals(16383,c.rightX.toInt())
  pad.reset();assertEquals(0,pad.toController().rightX.toInt())
 }
}
