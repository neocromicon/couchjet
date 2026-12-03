package dev.couchjet.android

import android.content.Context
import android.content.Intent
import android.os.*
import android.util.AtomicFile
import java.io.File
import java.lang.ref.WeakReference
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import org.json.JSONArray
import org.json.JSONObject
import uniffi.rp_ffi.EngineEvent
import uniffi.rp_ffi.EngineController

/** Owned by the main looper. No ordinary release can arm this coordinator. */
object BenchmarkRuntime {
    private val main = Handler(Looper.getMainLooper())
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var armed = false
    private var original: JSONObject? = null
    @Volatile private var current: Run? = null
    private val keys = listOf("picture.quality","picture.frameRate","picture.hdr","picture.smootherMotion","framegen.quality","framegen.sourceClock","framegen.readerHandoff","framegen.hybridRetirement","framegen.fused","framegen.fences","framegen.reduce","framegen.invasive","framegen.autoLoad","framegen.profiling","framegen.features","framegen.debug","framegen.consistency","framegen.residual")
    private fun root(c: Context) = File(c.filesDir,"benchmark").apply { mkdirs() }
    private fun backup(c: Context) = File(root(c),"original-config.json")
    private fun prefs(c: Context) = c.getSharedPreferences("couchjet",Context.MODE_PRIVATE)
    private fun snapshot(c: Context): JSONObject {
        val all=prefs(c).all; val out=JSONObject()
        for(key in keys) if(all.containsKey(key)) {val v=all[key]!!;out.put(key,JSONObject().put("type",v.javaClass.simpleName).put("value",v))}
        return out
    }
    private fun hash(o: JSONObject) = MessageDigest.getInstance("SHA-256").digest(o.toString().toByteArray()).joinToString(""){"%02x".format(it)}
    private fun restore(c: Context, removeBackup: Boolean): Boolean {
        val saved=original ?: backup(c).takeIf { it.exists() }?.let { JSONObject(it.readText()) } ?: return true
        val edit=prefs(c).edit()
        for(key in keys) {
            edit.remove(key)
            if(!saved.has(key))continue
            val v=saved.getJSONObject(key)
            when(v.getString("type")) {
                "String" -> edit.putString(key,v.getString("value"))
                "Boolean" -> edit.putBoolean(key,v.getBoolean("value"))
                "Integer" -> edit.putInt(key,v.getInt("value"))
                "Float" -> edit.putFloat(key,v.getDouble("value").toFloat())
                "Long" -> edit.putLong(key,v.getLong("value"))
                else -> error("Unsupported preference type")
            }
        }
        check(edit.commit())
        val ok=hash(saved)==hash(snapshot(c))
        if(ok && removeBackup) backup(c).delete()
        return ok
    }
    fun recover(c: Context) { if(backup(c).exists()) { original=JSONObject(backup(c).readText());check(restore(c,true));original=null } }
    fun command(c: Context, method: String, input: JSONObject): JSONObject {
        check(BuildConfig.BENCHMARK_AVAILABLE)
        val task=FutureTask { try {execute(c.applicationContext,method,input)}catch(t:Throwable){current?.takeIf{!it.finished}?.let{finish(c,it,"command_failed")}; if(current==null)restore(c,false);status().put("error",t.javaClass.simpleName)} }
        main.post(task)
        return task.get(12,TimeUnit.SECONDS)
    }
    private fun execute(c: Context, method: String, input: JSONObject): JSONObject {
        when(method) {
            "status" -> return status()
            "heartbeat" -> { current?.takeIf { !it.finished && !it.finishing }?.lease?.renew(SystemClock.elapsedRealtime()); return status() }
            "arm" -> {
                require(input.optBoolean("scene_ready",false)) { "Explicit scene confirmation required" }
                check(current?.finished != false)
                if(!armed) {
                    original=snapshot(c)
                    val file=AtomicFile(backup(c)); val stream=file.startWrite()
                    try {stream.write(original!!.toString().toByteArray());file.finishWrite(stream)} catch(t:Throwable){file.failWrite(stream);throw t}
                    armed=true
                }
                return status()
            }
            "disarm", "restore" -> { current?.takeIf { !it.finished }?.let { finish(c,it,"host_disarm");return status() };check(restore(c,true));armed=false;original=null;return status() }
            "abort" -> { current?.takeIf { !it.finished }?.let { finish(c,it,"host_abort") };return status() }
            "begin" -> {
                val r=requireNotNull(current);check(r.phase=="awaiting_scene" && !r.finished)
                r.lease.begin(SystemClock.elapsedRealtime());r.phase="warming";r.motionStartedNs=System.nanoTime();return status()
            }
            "start" -> {
                check(armed && current?.finished != false)
                val s=BenchmarkSpec(input.getString("name"),FrameGenerationQuality.valueOf(input.optString("profile","AdaptiveSelect")),input.optBoolean("reader"),input.optBoolean("clock"),input.optBoolean("fences"),input.optBoolean("hybrid"),input.optInt("warm_seconds",30),input.optInt("seconds",60),input.optDouble("stick_x",0.5).toFloat())
                check(root(c).usableSpace>256L*1024*1024) { "Insufficient benchmark storage" }
                val library=Library(c);val console=library.console(library.selected) ?: error("No saved console selected")
                check(console.isPaired) { "Selected console is not already registered" }
                apply(c,s)
                val r=Run(c,s);current=r
                NativeWindow.benchmarkStart(s.warmSeconds+s.seconds+30)
                startLog(r)
                c.startActivity(Intent(c,StreamActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    .putExtra("benchmark_run_id",r.id).putExtra(StreamActivity.EXTRA_ID,console.id).putExtra(StreamActivity.EXTRA_ADDRESS,console.address)
                    .putExtra(StreamActivity.EXTRA_HOST_ID,console.hostId).putExtra(StreamActivity.EXTRA_NAME,console.name))
                monitor(c,r)
                return status()
            }
            else -> error("Unknown benchmark operation")
        }
    }
    private fun apply(c:Context,s:BenchmarkSpec) {
        AppSettings.of(c).apply {
            quality=Quality.Sharp;frameRate=30;hdr=false;smootherMotion=true
            frameGenerationQuality=s.profile;frameGenerationFeatures=15;frameGenerationDebug=FrameGenerationDebug.Off
            frameGenerationConsistency=1.5f;frameGenerationResidual=.12f;detectorReduction=true
            fusedMobile=false;frameGenerationAutoLoad=false;frameGenerationProfiling=false;invasiveProfiling=false
            readerHandoff=s.reader;stableSourceClock=s.clock;experimentalFences=s.fences;hybridRetirement=s.hybrid
        }
        check(prefs(c).edit().commit())
    }
    fun configuration(c:Context):JSONObject {
        val s=AppSettings.of(c)
        return JSONObject().put("profile",s.frameGenerationQuality.name).put("profile_id",s.frameGenerationQuality.id)
            .put("height",1080).put("fps_requested",s.frameRate).put("quality",s.quality.name).put("hdr",s.hdr)
            .put("smoother",s.smootherMotion).put("features",s.frameGenerationFeatures).put("debug",s.frameGenerationDebug.name)
            .put("consistency",s.frameGenerationConsistency).put("residual",s.frameGenerationResidual)
            .put("detector",s.detectorReduction).put("reader",s.readerHandoff).put("clock",s.stableSourceClock)
            .put("fences",s.experimentalFences).put("hybrid",s.hybridRetirement).put("fusion",s.fusedMobile)
            .put("auto_load",s.frameGenerationAutoLoad).put("profiling",s.frameGenerationProfiling).put("invasive",s.invasiveProfiling)
    }
    private class Run(val context:Context,val spec:BenchmarkSpec) {
        val id=spec.name+"_"+UUID.randomUUID().toString().take(8)
        val folder=File(root(context),"runs/$id").apply{mkdirs()}
        val lease=BenchmarkLease(spec,SystemClock.elapsedRealtime())
        val requested=configuration(context)
        val pad=PadState{}
        val stats=JSONArray();val telemetry=JSONArray();val ended=CompletableDeferred<Unit>()
        var activity=WeakReference<StreamActivity>(null)
        var thermalStatus=context.getSystemService(PowerManager::class.java).currentThermalStatus
        var thermalListener: PowerManager.OnThermalStatusChangedListener?=null
        var phase="connecting";var reason:String?=null;@Volatile var finishing=false;@Volatile var finished=false;var restored=false
        val createdMs=SystemClock.elapsedRealtime();@Volatile var lastStatsMs=createdMs;@Volatile var lastVideoMs=createdMs
        var motionStartedNs=0L;var measurementStartNs=0L;var measurementEndNs=0L
        var startReport="";var endReport="";var logProcess:java.lang.Process?=null
        var logJob:Job?=null;var telemetryJob:Job?=null
        var previousStatsNs=0L;var lastAxis=Float.NaN
    }
    private fun finite(n:Float):Any = if(n.isFinite()) n else JSONObject.NULL
    private fun status():JSONObject {
        val r=current
        return JSONObject().put("benchmark_build",BuildConfig.BENCHMARK_AVAILABLE).put("version_code",BuildConfig.VERSION_CODE)
            .put("source_commit",BuildConfig.SOURCE_COMMIT).put("armed",armed).put("run_id",r?.id ?: "").put("phase",r?.phase ?: "idle")
            .put("finished",r?.finished ?: true).put("reason",r?.reason ?: JSONObject.NULL)
            .put("configuration_restored",r?.restored ?: true).put("configuration",r?.requested ?: JSONObject.NULL)
            .put("measurement_start_ns",r?.measurementStartNs ?: 0).put("measurement_end_ns",r?.measurementEndNs ?: 0)
    }
    fun attach(a:StreamActivity) { current?.takeIf { !it.finished && a.intent.getStringExtra("benchmark_run_id")==it.id }?.activity=WeakReference(a) }
    fun owns(a:StreamActivity) = BuildConfig.BENCHMARK_AVAILABLE && current?.let { !it.finished && it.activity.get()===a } == true
    fun controller(a:StreamActivity):EngineController? {
        val r=current ?: return null
        if(!owns(a))return null
        val x=if(r.finishing)0f else r.lease.axis(SystemClock.elapsedRealtime())
        if(x!=r.lastAxis) {r.pad.reset();if(x!=0f)r.pad.hold(Long.MIN_VALUE,left=StickValue.Centre,right=StickValue(x,0f));r.lastAxis=x}
        return r.pad.toController()
    }
    fun stopping(a:StreamActivity) {
        if(!owns(a))return
        a.benchmarkNeutral()
        val r=current!!
        if(!r.finishing)finish(r.context,r,"stream_stopped")
    }
    fun engineEvent(a:StreamActivity,event:EngineEvent) {
        val r=current ?: return
        if(r.finished||r.activity.get()!==a)return
        val at=System.nanoTime()
        if(event is EngineEvent.Ended)r.ended.complete(Unit)
        if(event is EngineEvent.Stats) synchronized(r) {
            if(r.stats.length()<5000) with(event.stats) {
                r.stats.put(JSONObject().put("at_ns",at).put("interval_start_ns",r.previousStatsNs)
                    .put("fps_presented",finite(fpsPresented)).put("fps_net",finite(fpsNet)).put("fps_generated",finite(fpsGenerated))
                    .put("decode_ms",finite(decodeMs)).put("assembly_ms",finite(assemblyMs)).put("glass_ms",finite(glassMs))
                    .put("mbps",finite(mbps)).put("rtt_ms",finite(rttMs)).put("loss_pct",finite(lossPct)).put("frames_dropped",framesDropped.toString())
                    .put("framegen_behind",framegenBehind))
                r.previousStatsNs=at;r.lastStatsMs=SystemClock.elapsedRealtime()
                if(fpsPresented>1f && fpsNet>1f)r.lastVideoMs=r.lastStatsMs
            }
        }
        if(event !is EngineEvent.Streaming && event !is EngineEvent.Ended && event !is EngineEvent.PasscodeNeeded && event !is EngineEvent.Reconnecting)return
        main.post {
            if(r!==current||r.finishing)return@post
            when(event) {
                is EngineEvent.Streaming -> {
                    if(event.width.toInt()!=1920||event.height.toInt()!=1080||!event.hevc||event.hdr)finish(r.context,r,"unexpected_stream_format")
                    else if(r.phase=="connecting")r.phase="awaiting_scene"
                }
                EngineEvent.Reconnecting -> finish(r.context,r,"connection_lost")
                is EngineEvent.Ended -> finish(r.context,r,"stream_ended")
                is EngineEvent.PasscodeNeeded -> finish(r.context,r,"unexpected_passcode_prompt")
                else -> {}
            }
        }
    }
    private fun monitor(c:Context,r:Run) {
        r.thermalListener=PowerManager.OnThermalStatusChangedListener { status -> r.thermalStatus=status;if(status>=PowerManager.THERMAL_STATUS_CRITICAL)finish(c,r,"critical_thermal_status") }
        c.getSystemService(PowerManager::class.java).addThermalStatusListener(c.mainExecutor,r.thermalListener!!)
        scope.launch {
            while(r===current && !r.finishing) {
                val now=SystemClock.elapsedRealtime()
                val reason=when {
                    r.lease.expired(now) -> "host_lease_expired"
                    now-r.createdMs>60_000 && r.phase=="connecting" -> "connect_timeout"
                    now-r.createdMs>120_000 && r.phase=="awaiting_scene" -> "scene_gate_timeout"
                    r.phase in listOf("warming","measuring") && (now-r.lastStatsMs>10_000 || now-r.lastVideoMs>10_000) -> "video_stats_stalled"
                    r.thermalStatus>=PowerManager.THERMAL_STATUS_CRITICAL -> "critical_thermal_status"
                    runCatching { NativeWindow.benchmarkFailed() }.getOrDefault(true) -> "native_errors_or_capture_overflow"
                    else -> null
                }
                if(reason!=null){finish(c,r,reason);break}
                if(r.phase=="warming" && now>=r.lease.measurementStartMs()!!) {
                    r.phase="measuring"
                    r.measurementStartNs=r.motionStartedNs+r.spec.warmSeconds*1_000_000_000L
                    r.startReport=NativeWindow.frameGenerationReport()
                    r.folder.resolve("start.txt").writeText(r.startReport)
                }
                if(r.phase=="measuring" && r.lease.complete(now)) {finish(c,r,null);break}
                delay(100)
            }
        }
        r.telemetryJob=scope.launch(Dispatchers.IO) {
            while(!r.finishing) {
                val battery=c.registerReceiver(null,android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                val sample=JSONObject().put("at_ns",System.nanoTime())
                    .put("battery_temperature_c",battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE,0)?.div(10.0) ?: JSONObject.NULL)
                    .put("battery_level",battery?.getIntExtra(BatteryManager.EXTRA_LEVEL,-1) ?: -1)
                    .put("plugged",battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED,-1) ?: -1)
                    .put("battery_status",battery?.getIntExtra(BatteryManager.EXTRA_STATUS,-1) ?: -1)
                    .put("thermal_status",c.getSystemService(PowerManager::class.java).currentThermalStatus)
                    .put("pss_kb",Debug.getPss()).put("cpu_time_ms",Process.getElapsedCpuTime())
                val mode=r.activity.get()?.display?.mode
                sample.put("display_hz",mode?.refreshRate ?: JSONObject.NULL).put("display_mode_id",mode?.modeId ?: JSONObject.NULL)
                synchronized(r){r.telemetry.put(sample)}
                if(battery?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE,0)?.let{it>=450}==true)main.post{finish(c,r,"battery_temperature_limit")}
                delay(10_000)
            }
        }
    }
    fun interrupted(a:StreamActivity) { if(owns(a))current?.let {finish(it.context,it,"user_interaction")} }
    private fun finish(c:Context,r:Run,why:String?) {
        if(r.finishing||r.finished)return
        r.thermalListener?.let{c.getSystemService(PowerManager::class.java).removeThermalStatusListener(it)}
        r.finishing=true;r.reason=why;r.phase="neutralizing";r.lease.release();r.pad.reset();r.lastAxis=0f
        if(r.measurementStartNs>0)r.measurementEndNs=if(why==null)r.measurementStartNs+r.spec.seconds*1_000_000_000L else System.nanoTime()
        r.activity.get()?.benchmarkNeutral()
        // Allow several regular controller sends carrying neutral before the orderly disconnect.
        main.postDelayed({
            r.activity.get()?.benchmarkFinish()
            r.phase="exporting"
            scope.launch(Dispatchers.IO) {
                try {
                    check(withTimeoutOrNull(8000){r.ended.await();true}==true) { "Stream did not finish" }
                    r.logProcess?.destroy();withTimeoutOrNull(2000){r.logJob?.join()};r.logJob?.cancel();r.telemetryJob?.cancelAndJoin()
                    NativeWindow.benchmarkStop()
                    r.endReport=NativeWindow.frameGenerationReport()
                    r.folder.resolve("end.txt").writeText(r.endReport)
                    r.folder.resolve("native.json").writeText(NativeWindow.benchmarkData())
                    r.folder.resolve("stats.json").writeText(synchronized(r){r.stats.toString()})
                    r.folder.resolve("telemetry.json").writeText(synchronized(r){r.telemetry.toString()})
                    val device=Diagnostics.Device("${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}) benchmark", "Android ${Build.VERSION.RELEASE} API ${Build.VERSION.SDK_INT}","${Build.MANUFACTURER} ${Build.MODEL}")
                    val text=Diagnostics.text(Diagnostics.log,device,LastCrash.section(c),Library.savedSecrets(c)+listOfNotNull(Pairing.accountId(c),Pairing.onlineId(c)))+"\n\nFrame generation\n"+r.endReport
                    r.folder.resolve("report.txt").writeText(text)
                } catch(t:Throwable) {r.reason="export_failed_${t.javaClass.simpleName}"}
                finally {
                    NativeWindow.benchmarkRelease()
                    withContext(Dispatchers.Main) {
                        r.restored=runCatching{restore(c,false)}.getOrDefault(false)
                        if(!r.restored)r.reason="configuration_restore_failed"
                        r.finished=true;r.phase=if(r.reason==null)"done" else "aborted"
                        val meta=JSONObject().put("schema",1).put("run_id",r.id).put("name",r.spec.name)
                            .put("stream_ended",r.ended.isCompleted).put("phase",r.phase).put("reason",r.reason ?: JSONObject.NULL).put("configuration_restored",r.restored)
                            .put("version_code",BuildConfig.VERSION_CODE).put("source_commit",BuildConfig.SOURCE_COMMIT)
                            .put("configuration",r.requested).put("stick_x",r.spec.stickX).put("stick_y",0)
                            .put("encoded_right_x",(r.spec.stickX*32767f).toInt()).put("buttons",0).put("left_stick","neutral")
                            .put("warm_seconds",r.spec.warmSeconds).put("seconds",r.spec.seconds)
                            .put("motion_start_ns",r.motionStartedNs).put("measurement_start_ns",r.measurementStartNs).put("measurement_end_ns",r.measurementEndNs)
                            .put("original_configuration_sha256",original?.let(::hash) ?: "unavailable")
                            .put("restored_configuration_sha256",hash(snapshot(c)))
                        r.folder.resolve("meta.json").writeText(meta.toString(2))
                    }
                }
            }
        },200)
    }
    private fun startLog(r:Run) {
        val secrets=Library.savedSecrets(r.context)+listOfNotNull(Pairing.accountId(r.context),Pairing.onlineId(r.context))
        val redact=Diagnostics.Redactor(secrets)
        r.logJob=scope.launch(Dispatchers.IO) {
            try {
                val process=ProcessBuilder("logcat","--pid=${Process.myPid()}","-v","threadtime","-T","1").start();r.logProcess=process
                r.folder.resolve("logcat.txt").bufferedWriter().use {writer->
                    process.inputStream.bufferedReader().useLines{lines->lines.takeWhile{!r.finished}.forEach{writer.appendLine(redact(it))}}
                }
            } catch(t:Throwable){r.folder.resolve("logcat.txt").appendText("\nlogcat unavailable: ${t.javaClass.simpleName}\n")}
        }
    }
    fun exportFile(c:Context,id:String,kind:String):File {
        require(id.matches(Regex("[A-Za-z0-9_-]{1,64}")))
        val files=mapOf("meta" to "meta.json","stats" to "stats.json","native" to "native.json","telemetry" to "telemetry.json","report" to "report.txt","logcat" to "logcat.txt","start" to "start.txt","end" to "end.txt")
        val file=File(root(c),"runs/$id/${requireNotNull(files[kind])}")
        check(file.isFile)
        return file
    }
}
