package dev.omp.lan

import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.compose.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import org.json.*

import com.journeyapps.barcodescanner.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.Lifecycle

class Main: ComponentActivity() {
    override fun onCreate(savedInstanceState:android.os.Bundle?) {
        super.onCreate(null)
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE)
        setContent {
            MaterialTheme(colorScheme=if(isSystemInDarkTheme()) darkColorScheme() else lightColorScheme()) {
                Surface(Modifier.fillMaxSize()) { App() }
            }
        }
    }
    override fun onSaveInstanceState(outState:android.os.Bundle) {
        super.onSaveInstanceState(outState)
        outState.clear()
    }
}

@Composable fun Field(label:String,value:String,secret:Boolean=false,change:(String)->Unit) {
    OutlinedTextField(value,change,Modifier.fillMaxWidth(),label={Text(label)},maxLines=6,
        visualTransformation=if(secret) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions=androidx.compose.foundation.text.KeyboardOptions(
            keyboardType=if(secret) KeyboardType.Password else KeyboardType.Text,autoCorrectEnabled=false))
}
@Composable fun Bar(content:@Composable ()->Unit) {
    Row(Modifier.horizontalScroll(rememberScrollState()),horizontalArrangement=Arrangement.spacedBy(6.dp)) { content() }
}
@Composable fun Pick(label:String,options:List<String>,choose:(Int)->Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        OutlinedButton({open=true}) { Text("$label ▾",maxLines=2) }
        DropdownMenu(open,{open=false}) {
            options.forEachIndexed { i,name ->
                DropdownMenuItem(text={Text(name)},onClick={open=false;choose(i)})
            }
        }
    }
}
@Composable fun Read(value:String) {
    SelectionContainer { Text(value,style=MaterialTheme.typography.bodySmall,fontFamily=androidx.compose.ui.text.font.FontFamily.Monospace) }
}

class Desk(val vault:Vault,val scope:CoroutineScope) {
    var saved=vault.read()
    var host by mutableStateOf(saved.s("origin").takeIf { it.isNotEmpty() }?.let { Host(it,saved.s("cookie")) })
    var device by mutableStateOf(obj())
    var error by mutableStateOf("")
    var network by mutableStateOf("")
    var busy by mutableStateOf(false)
    var workspaces by mutableStateOf(emptyList<JSONObject>())
    var sessions by mutableStateOf(emptyList<JSONObject>())
    var workspace by mutableStateOf(obj())
    var root by mutableStateOf(obj())
    var session by mutableStateOf(obj())
    var tab by mutableStateOf("Chat")
    var draft by mutableStateOf("")
    val api get()=host!!
    val base get()="workspaces/${workspace.s("id")}/roots/${root.s("id")}"
    val route get()="sessions/${session.s("id")}"
    val target get()=listOf(api.origin,workspace.s("project"),workspace.s("name"),root.s("path"),session.s("name")).filter{it.isNotEmpty()}.joinToString(" · ")
    fun ids()=obj("workspace_id" to workspace.s("id"),"root_id" to root.s("id"))
    fun can(permission:String)=device.rows("scopes").any{it.s("label")==permission}
    fun clear(reason:String) {
        vault.clear()
        saved=obj()
        host=null
        device=obj()
        workspaces=emptyList()
        sessions=emptyList()
        workspace=obj()
        root=obj()
        session=obj()
        draft=""
        network=""
        tab="Chat"
        error=reason
    }
    fun explain(e:Exception):String = when(e) {
        is CancellationException -> throw e
        is javax.net.ssl.SSLException -> "Certificate or HTTPS trust failed. Check the address and CA."
        is java.io.IOException -> "Host unreachable. Check LAN access."
        is Failure -> if(e.status==401) { clear("Access revoked or expired. Pair again."); error } else e.message.orEmpty()
        else -> "Invalid input or unexpected host response."
    }
    fun run(block:suspend ()->Unit) {
        if(busy)return
        busy=true
        error=""
        val peer=host
        scope.launch {
            try { block() }
            catch(e:Exception) { if(host===peer) error=explain(e) }
            finally { busy=false }
        }
    }
    fun select(w:JSONObject,r:JSONObject=w.rows("roots").firstOrNull()?:obj(),s:JSONObject=obj()) {
        if(host==null)return
        workspace=w
        root=r
        session=s
        draft=""
        saved.put("w",w.s("id")).put("r",r.s("id")).put("s",s.s("id"))
        vault.save(saved)
    }
    suspend fun refresh() {
        val peer=api
        val ws=peer.call("workspaces").rows()
        val ss=peer.call("sessions").rows()
        if(host!==peer)return
        workspaces=ws
        sessions=ss
        val w=ws.find{it.s("id")==saved.s("w")}?:ws.firstOrNull()?:obj()
        val roots=w.rows("roots")
        val r=roots.find{it.s("id")==saved.s("r")}?:roots.firstOrNull()?:obj()
        val s=ss.find{it.s("id")==saved.s("s") && it.s("root_id")==r.s("id")}?:obj()
        val previous=draft
        val same=session.s("id")==s.s("id")
        select(w,r,s)
        if(same) draft=previous
    }
    suspend fun action(name:String,data:JSONObject=obj()) {
        val peer=api
        val fingerprint=java.security.MessageDigest.getInstance("SHA-256")
            .digest("$route/$name/$data".toByteArray())
        val key=java.util.Base64.getEncoder().encodeToString(fingerprint)
        val request=saved.s(key).ifEmpty{id()}
        saved.put(key,request)
        vault.save(saved)
        peer.call("$route/actions",obj("id" to request,"action" to name,"data" to data))
        if(host===peer) {
            saved.remove(key)
            vault.save(saved)
        }
    }
}

@Composable fun Main.App() {
    val scope=rememberCoroutineScope()
    val d=remember { Desk(Vault(this),scope) }
    val peer=d.host
    var code by remember(peer){mutableStateOf("")}
    LaunchedEffect(peer) {
        if(peer==null)return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            var load=true
            while(isActive && d.host===peer) {
                try {
                    if(peer.cookie.startsWith("__Host-omp-pair=")) {
                        val pending=peer.call("remote/pairing")
                        code=pending.s("code")
                        when(pending.s("status")) {
                            "denied" -> d.clear("Desktop declined pairing.")
                            "approved" -> withContext(NonCancellable) {
                                peer.call("remote/pairing/claim",obj())
                                if(d.host===peer) d.vault.save(d.saved.put("cookie",peer.cookie))
                            }
                        }
                    } else {
                        val me=peer.call("remote/me")
                        if(d.device.has("id") && me.s("scopes")!=d.device.s("scopes")) {
                            d.clear("Permissions changed. Pair again.")
                            break
                        }
                        d.device=me
                        if(load && d.can("view")) d.refresh()
                        load=false
                    }
                    d.network=""
                } catch(e:Exception) {
                    if(e is Failure && e.status in listOf(404,410) && !d.device.has("id")) d.clear("Invitation expired.")
                    else d.network=d.explain(e)
                    load=true
                }
                delay(if(d.device.has("id"))2500 else 800)
            }
        }
    }
    Column(Modifier.safeDrawingPadding().imePadding().padding(horizontal=14.dp)) {
        val warning=d.network.ifEmpty{d.error}
        if(warning.isNotEmpty()) Text(warning,Modifier.clickable{d.error=""},color=MaterialTheme.colorScheme.error,maxLines=3)
        if(d.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if(peer==null) {
            var link by remember { mutableStateOf("") }
            val scan=rememberLauncherForActivityResult(ScanContract()){it.contents?.let{link=it}}
            Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                Spacer(Modifier.height(20.dp))
                Text("Connect to OMP",style=MaterialTheme.typography.headlineMedium)
                Text("On Windows, open Host → Pair a device. Check the HTTPS address before connecting.")
                Field("Invitation or HTTPS address",link){link=it}
                Bar {
                    Button({d.run {
                        val url=link.trim().toHttpUrl()
                        require(url.isHttps && url.username.isEmpty() && url.password.isEmpty() &&
                            url.encodedPath=="/" && url.query==null && (url.fragment==null || url.fragment!!.startsWith("pair=")))
                        val next=Host(url.newBuilder().fragment(null).build().toString().trimEnd('/'))
                        next.call("remote/pairing",obj("name" to android.os.Build.MODEL,"challenge" to url.fragment?.removePrefix("pair=")))
                        d.saved=obj("origin" to next.origin,"cookie" to next.cookie)
                        d.vault.save(d.saved)
                        d.host=next
                    }}) {Text("Connect")}
                    OutlinedButton({scan.launch(ScanOptions().setDesiredBarcodeFormats("QR_CODE").setBeepEnabled(false))}) {Text("Scan QR")}
                }
            }
        } else if(!d.device.has("id")) {
            Text(peer.origin)
            Text(if(code.isEmpty()) "Connecting…" else "Approve on Windows")
            Text(code,style=MaterialTheme.typography.headlineLarge)
            TextButton({d.clear("")}){Text("Forget connection")}
        } else key(peer) {
            val tabs=listOf("Chat" to "view","Sessions" to "view","Files" to "files","Review" to "review","Terminal" to "terminal","Manage" to "admin")
                .filter{d.can(it.second)}.map{it.first}+"Device"
            if(d.tab !in tabs)d.tab="Device"
            Row(verticalAlignment=androidx.compose.ui.Alignment.CenterVertically) {
                Pick(d.tab,tabs){if(!d.busy)d.tab=tabs[it]}
                Text(d.target,Modifier.clickable{if(!d.busy && d.can("view"))d.tab="Sessions"}.padding(start=8.dp),style=MaterialTheme.typography.labelSmall)
            }
            HorizontalDivider()
            BackHandler(d.tab!="Chat" && d.can("view")){if(!d.busy)d.tab="Chat"}
            key(d.base,d.route) {
                when {
                    d.tab=="Device" -> Column(Modifier.verticalScroll(rememberScrollState())) {
                        Text("Device permissions")
                        Read(d.device.toString(2))
                        Button({d.run{peer.call("remote/me",null,"DELETE");d.clear("")}}){Text("Sign out")}
                        TextButton({if(!d.busy)d.clear("")}){Text("Forget locally")}
                    }
                    d.tab=="Sessions" || !d.root.has("id") || (d.tab=="Chat" && !d.session.has("id")) -> Sessions(d)
                    d.tab=="Chat" -> Chat(d)
                    else -> Tools(d)
                }
            }
        }
    }
}

@Composable fun Sessions(d:Desk) {
    Column(Modifier.verticalScroll(rememberScrollState())) {
        Bar {
            Pick("Workspace",d.workspaces.map{it.s("project")+" / "+it.s("name")}){if(!d.busy)d.select(d.workspaces[it])}
            val roots=d.workspace.rows("roots")
            Pick("Root",roots.map{it.s("path")}){if(!d.busy)d.select(d.workspace,roots[it])}
            TextButton({d.run{d.refresh()}}){Text("Refresh")}
        }
        d.sessions.filter{it.s("root_id")==d.root.s("id")}.forEach {
            TextButton({if(!d.busy){d.select(d.workspace,d.root,it);d.tab="Chat"}}){Text(it.s("name")+" · "+it.s("id").take(8))}
        }
        if(d.can("create_sessions") && d.root.has("id")) {
            var name by remember{mutableStateOf("")}
            var model by remember{mutableStateOf("")}
            var histories by remember{mutableStateOf(emptyList<JSONObject>())}
            fun create(path:String?=null)=d.run {
                val body=d.ids().put("name",name.ifBlank{"Android session"}).put("resume",path)
                if(model.isNotBlank())body.put("model",model)
                val s=d.api.call("sessions",body)
                d.select(d.workspace,d.root,s)
                d.tab="Chat"
                d.refresh()
            }
            Field("Session name",name){name=it}
            Field("Provider/model (optional)",model){model=it}
            Bar {
                Button({create()}){Text("Create")}
                TextButton({d.run{histories=d.api.call("${d.base}/sessions?q=${Uri.encode(name)}").rows("sessions")}}){Text("Find saved")}
            }
            histories.forEach{TextButton({create(it.s("path"))}){Text(it.s("name")+" "+it.s("path"))}}
        }
    }
}
