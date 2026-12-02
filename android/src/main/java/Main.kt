package dev.omp.lan

import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.compose.*
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.repeatOnLifecycle
import com.journeyapps.barcodescanner.*
import kotlinx.coroutines.*
import org.json.*

class Main : ComponentActivity() {
    override fun onCreate(savedInstanceState: android.os.Bundle?) {
        super.onCreate(null)
        enableEdgeToEdge()
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE)
        setContent {
            MaterialTheme(
                colorScheme =
                    if (isSystemInDarkTheme())
                        darkColorScheme(
                            primary = Color(0xffb9afff),
                            surface = Color(0xff111520),
                            onSurface = Color(0xffeef0fa),
                            surfaceContainer = Color(0xff202639),
                            primaryContainer = Color(0xff34305e),
                            outlineVariant = Color(0xff41485e),
                        )
                    else
                        lightColorScheme(
                            primary = Color(0xff5043ad),
                            surface = Color(0xfff4f6fc),
                            onSurface = Color(0xff192237),
                            surfaceContainer = Color.White,
                            primaryContainer = Color(0xffe6e3ff),
                            onSurfaceVariant = Color(0xff495770),
                            outlineVariant = Color(0xffd1d7e6),
                        )
            ) {
                Surface(Modifier.fillMaxSize()) { App() }
            }
        }
    }

    override fun onSaveInstanceState(outState: android.os.Bundle) {
        super.onSaveInstanceState(outState)
        outState.clear()
    }
}

@Composable
fun Field(
    label: String,
    value: String,
    secret: Boolean = false,
    lines: Int = 6,
    minLines: Int = 1,
    change: (String) -> Unit,
) {
    OutlinedTextField(
        value,
        change,
        Modifier.fillMaxWidth(),
        label = { Text(label) },
        maxLines = lines,
        minLines = minLines,
        shape = RoundedCornerShape(14.dp),
        colors =
            OutlinedTextFieldDefaults.colors(
                unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainer,
                focusedContainerColor = MaterialTheme.colorScheme.surfaceContainer,
            ),
        visualTransformation =
            if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions =
            androidx.compose.foundation.text.KeyboardOptions(
                keyboardType = if (secret) KeyboardType.Password else KeyboardType.Text,
                autoCorrectEnabled = false,
            ),
    )
}

@Composable
fun Bar(content: @Composable () -> Unit) {
    Row(
        Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        content()
    }
}

@Composable
fun Pick(label: String, options: List<String>, choose: (Int) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        OutlinedButton({ open = true }) { Text("$label ▾", maxLines = 2) }
        DropdownMenu(open, { open = false }) {
            options.forEachIndexed { i, name ->
                DropdownMenuItem(
                    text = { Text(name) },
                    onClick = {
                        open = false
                        choose(i)
                    },
                )
            }
        }
    }
}

@Composable
fun Read(value: String) {
    SelectionContainer {
        Text(
            value,
            style = MaterialTheme.typography.bodySmall,
            fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
        )
    }
}

class Desk(val vault: Vault, val scope: CoroutineScope) {
    var saved = vault.read()
    var host by
        mutableStateOf(
            saved.s("origin").takeIf { it.isNotEmpty() }?.let { Host(it, saved.s("cookie")) }
        )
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
    val images = mutableStateListOf<JSONObject>()
    var draft by mutableStateOf("")
    val api
        get() = host!!

    val base
        get() = "workspaces/${workspace.s("id")}/roots/${root.s("id")}"

    val route
        get() = "sessions/${session.s("id")}"

    val target
        get() =
            listOf(
                    api.origin,
                    workspace.s("project"),
                    workspace.s("name"),
                    root.s("path"),
                    session.s("name"),
                    session.s("id").take(8),
                )
                .filter { it.isNotEmpty() }
                .joinToString(" · ")

    fun ids() = obj("workspace_id" to workspace.s("id"), "root_id" to root.s("id"))

    fun can(permission: String) = device.rows("scopes").any { it.s("label") == permission }

    fun clear(reason: String) {
        vault.clear()
        saved = obj()
        host = null
        device = obj()
        workspaces = emptyList()
        sessions = emptyList()
        workspace = obj()
        root = obj()
        session = obj()
        images.clear()
        draft = ""
        network = ""
        tab = "Chat"
        error = reason
    }

    fun explain(e: Exception): String =
        when (e) {
            is CancellationException -> throw e
            is javax.net.ssl.SSLException ->
                "Certificate or HTTPS trust failed. Check the address and CA."
            is java.io.IOException -> "Host unreachable. Check LAN access."
            is Failure ->
                if (e.status == 401) {
                    clear("Access revoked or expired. Pair again.")
                    error
                } else e.message.orEmpty()
            else -> "Invalid input or unexpected host response."
        }

    fun run(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = ""
        val peer = host
        scope.launch {
            try {
                block()
            } catch (e: Exception) {
                if (host === peer) error = explain(e)
            } finally {
                busy = false
            }
        }
    }

    fun select(
        w: JSONObject,
        r: JSONObject = w.rows("roots").firstOrNull() ?: obj(),
        s: JSONObject = obj(),
    ) {
        if (host == null) return
        workspace = w
        root = r
        if (session.s("id") != s.s("id")) {
            images.clear()
            draft = ""
        }
        session = s
        saved.put("w", w.s("id")).put("r", r.s("id")).put("s", s.s("id"))
        vault.save(saved)
    }

    suspend fun refresh() {
        val peer = api
        val ws = peer.call("workspaces").rows()
        val ss = peer.call("sessions").rows()
        if (host !== peer) return
        workspaces = ws
        sessions = ss
        val w = ws.find { it.s("id") == saved.s("w") } ?: ws.firstOrNull() ?: obj()
        val roots = w.rows("roots")
        val r = roots.find { it.s("id") == saved.s("r") } ?: roots.firstOrNull() ?: obj()
        val s = ss.find { it.s("id") == saved.s("s") && it.s("root_id") == r.s("id") } ?: obj()
        select(w, r, s)
    }

    suspend fun action(name: String, data: JSONObject = obj()) {
        val peer = api
        val fingerprint =
            java.security.MessageDigest.getInstance("SHA-256")
                .digest("$route/$name/$data".toByteArray())
        val key = java.util.Base64.getEncoder().encodeToString(fingerprint)
        val request = saved.s(key).ifEmpty { id() }
        saved.put(key, request)
        vault.save(saved)
        try {
            peer.call("$route/actions", obj("id" to request, "action" to name, "data" to data))
        } catch (e: java.io.IOException) {
            throw Failure(
                0,
                explain(e) +
                    " Delivery uncertain. Check history. An identical retry reuses the request ID.",
            )
        }
        if (host === peer) {
            saved.remove(key)
            vault.save(saved)
        }
    }
}

@Composable
fun Main.App() {
    val scope = rememberCoroutineScope()
    val d = remember { Desk(Vault(this), scope) }
    val peer = d.host
    var code by remember(peer) { mutableStateOf("") }
    LaunchedEffect(peer) {
        if (peer == null) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            var load = true
            while (isActive && d.host === peer) {
                try {
                    if (peer.cookie.startsWith("__Host-omp-pair=")) {
                        val pending = peer.call("remote/pairing")
                        code = pending.s("code")
                        when (pending.s("status")) {
                            "denied" -> d.clear("Desktop declined pairing.")
                            "approved" ->
                                withContext(NonCancellable) {
                                    peer.call("remote/pairing/claim", obj())
                                    if (d.host === peer)
                                        d.vault.save(d.saved.put("cookie", peer.cookie))
                                }
                        }
                    } else {
                        val me = peer.call("remote/me")
                        if (d.host !== peer) break
                        if (d.device.has("id") && me.s("scopes") != d.device.s("scopes")) {
                            val saved = d.saved
                            d.clear("Device permissions changed.")
                            d.saved = saved
                            d.vault.save(saved)
                            d.host = Host(peer.origin, peer.cookie)
                            break
                        }
                        d.device = me
                        if (load && d.can("view")) d.refresh()
                        load = false
                    }
                    d.network = ""
                } catch (e: Exception) {
                    if (e is Failure && e.status in listOf(404, 410) && !d.device.has("id"))
                        d.clear("Invitation expired.")
                    else d.network = d.explain(e)
                    load = true
                }
                delay(if (d.device.has("id")) 2500 else 800)
            }
        }
    }
    Column(Modifier.safeDrawingPadding().imePadding().padding(horizontal = 14.dp)) {
        val warning = if (peer == null) d.error else d.network.ifEmpty { d.error }
        if (warning.isNotEmpty())
            Text(
                warning,
                Modifier.clickable { d.error = "" },
                color = MaterialTheme.colorScheme.error,
                maxLines = 3,
            )
        if (d.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (peer == null) {
            var link by remember { mutableStateOf("") }
            val scan =
                rememberLauncherForActivityResult(ScanContract()) { it.contents?.let { link = it } }
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Spacer(Modifier.height(20.dp))
                Text(
                    "Connect to OMP",
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    "On Windows, open Host → Pair a device. Check the HTTPS address before connecting."
                )
                Field("Invitation or HTTPS address", link) { link = it }
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Button(
                        {
                            d.run {
                                val invitation = invitation(link)
                                val next = Host(invitation.first)
                                next.call(
                                    "remote/pairing",
                                    obj(
                                        "name" to android.os.Build.MODEL,
                                        "challenge" to invitation.second,
                                    ),
                                )
                                d.saved = obj("origin" to next.origin, "cookie" to next.cookie)
                                d.vault.save(d.saved)
                                d.host = next
                            }
                        },
                        modifier = Modifier.weight(1f),
                        enabled = link.isNotBlank() && !d.busy,
                    ) {
                        Text("Connect")
                    }
                    OutlinedButton(
                        {
                            scan.launch(
                                ScanOptions()
                                    .setDesiredBarcodeFormats("QR_CODE")
                                    .setBeepEnabled(false)
                            )
                        },
                        modifier = Modifier.weight(1f),
                    ) {
                        Text("Scan QR")
                    }
                }
            }
        } else if (!d.device.has("id")) {
            Text(peer.origin)
            Text(if (code.isEmpty()) "Connecting…" else "Approve on Windows")
            Text(code, style = MaterialTheme.typography.headlineLarge)
            TextButton({ d.clear("") }) { Text("Forget connection") }
        } else
            key(peer) {
                val tabs =
                    listOf(
                            "Chat" to "view",
                            "Sessions" to "view",
                            "Files" to "files",
                            "Review" to "review",
                            "Worktrees" to "review",
                            "Terminal" to "terminal",
                            "Manage" to "admin",
                        )
                        .filter { d.can(it.second) }
                        .map { it.first } + "Device"
                if (d.tab !in tabs) d.tab = "Device"
                val choosing = d.tab == "Chat" && !d.session.has("id")
                val title = if (choosing) "Sessions" else d.tab
                val palette = MaterialTheme.colorScheme
                var details by remember { mutableStateOf(false) }
                val typing =
                    WindowInsets.ime.getBottom(androidx.compose.ui.platform.LocalDensity.current) >
                        0
                val compact =
                    typing &&
                        androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp < 500
                if (compact)
                    Text(
                        d.session.s("name").ifEmpty { title } +
                            " · " +
                            peer.origin.removePrefix("https://") +
                            " · " +
                            d.workspace.s("name") +
                            " · " +
                            d.root.s("path"),
                        Modifier.fillMaxWidth()
                            .clickable { details = true }
                            .padding(vertical = 1.dp),
                        style = MaterialTheme.typography.labelMedium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                else
                    Row(
                        Modifier.fillMaxWidth().padding(vertical = 4.dp),
                        verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
                    ) {
                        Column(
                            Modifier.weight(1f).clickable { details = true }.padding(end = 8.dp)
                        ) {
                            Text(
                                d.session.s("name").ifEmpty {
                                    d.workspace.s("name").ifEmpty { "OMP GUI" }
                                },
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.Bold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                peer.origin.removePrefix("https://") +
                                    if (d.session.has("id")) " · " + d.session.s("id").take(8)
                                    else "",
                                style = MaterialTheme.typography.labelMedium,
                                color = palette.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        Pick(title, tabs) { if (!d.busy) d.tab = tabs[it] }
                    }
                if (!typing && d.root.has("id"))
                    Text(
                        (if (d.session.has("id")) d.workspace.s("name")
                        else d.workspace.s("project")) + " · " + d.root.s("path"),
                        Modifier.fillMaxWidth().clickable { details = true }.padding(bottom = 8.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = palette.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                if (details)
                    AlertDialog(
                        onDismissRequest = { details = false },
                        title = { Text("Current connection") },
                        text = { Read(d.target) },
                        confirmButton = {
                            TextButton({
                                details = false
                                if (d.can("view") && !d.busy) d.tab = "Sessions"
                            }) {
                                Text(if (d.can("view")) "Change session" else "Close")
                            }
                        },
                    )
                HorizontalDivider(color = palette.outlineVariant)
                BackHandler(d.tab != "Chat" && d.can("view")) { if (!d.busy) d.tab = "Chat" }
                key(d.base, d.route) {
                    when {
                        d.tab == "Device" ->
                            Column(Modifier.verticalScroll(rememberScrollState())) {
                                Text("Device permissions")
                                Read(d.device.toString(2))
                                Button({
                                    d.run {
                                        peer.call("remote/me", null, "DELETE")
                                        d.clear("")
                                    }
                                }) {
                                    Text("Sign out")
                                }
                                TextButton({ if (!d.busy) d.clear("") }) { Text("Forget locally") }
                            }
                        d.tab == "Sessions" ||
                            !d.root.has("id") ||
                            (d.tab == "Chat" && !d.session.has("id")) -> Sessions(d)
                        d.tab == "Chat" -> Chat(d)
                        else -> Tools(d)
                    }
                }
            }
    }
}

@Composable
fun WorkspaceEditor(d: Desk) {
    val options = listOf("Edit workspace", "Register paths", "Edit registration")
    var index by remember { mutableIntStateOf(0) }
    Pick(options[index], options) { index = it }
    if (index == 0) return
    key(index, d.workspace) {
        val edit = index == 2
        val w = if (edit) d.workspace else obj()
        var project by remember { mutableStateOf(w.s("project")) }
        var name by remember { mutableStateOf(w.s("name")) }
        val roots = remember { mutableStateListOf<JSONObject>().apply { addAll(w.rows("roots")) } }
        Field("Project", project) { project = it }
        Field("Workspace name", name) { name = it }
        roots.forEachIndexed { i, row ->
            Field("Windows root", row.s("path")) {
                roots[i] = obj("id" to row.opt("id"), "path" to it, "environment" to "windows")
            }
            Bar {
                TextButton({ roots.removeAt(i) }) { Text("Remove registration") }
                if (i > 0) TextButton({ roots.add(i - 1, roots.removeAt(i)) }) { Text("Move up") }
            }
        }
        Button({ roots.add(obj("environment" to "windows")) }) { Text("Add root") }
        Confirm(
            d,
            "Save workspace",
            "$project · $name\n" + roots.joinToString("\n") { it.s("path") },
        ) {
            val registration =
                roots.map {
                    obj(
                        "id" to it.opt("id"),
                        "path" to it.s("path"),
                        "environment" to it.s("environment").ifEmpty { "windows" },
                    )
                }
            val payload =
                obj("project" to project, "name" to name, "roots" to JSONArray(registration))
            val updated =
                if (edit)
                    d.api.call(
                        "workspaces/" + w.s("id"),
                        payload.put("expected", w.opt("revision")),
                        "PATCH",
                    )
                else d.api.call("workspaces", payload)
            d.select(updated)
            d.refresh()
            index = 0
        }
    }
}

@Composable
fun Sessions(d: Desk) {
    Column(Modifier.verticalScroll(rememberScrollState())) {
        Bar {
            Pick("Workspace", d.workspaces.map { it.s("project") + " / " + it.s("name") }) {
                if (!d.busy) d.select(d.workspaces[it])
            }
            val roots = d.workspace.rows("roots")
            Pick("Root", roots.map { it.s("path") }) {
                if (!d.busy) d.select(d.workspace, roots[it])
            }
            TextButton({ d.run { d.refresh() } }) { Text("Refresh") }
        }
        Heading("Sessions")
        var search by remember { mutableStateOf("") }
        if (d.sessions.size > 5) Field("Filter sessions", search) { search = it }
        d.sessions
            .filter { it.s("name").contains(search, true) }
            .sortedByDescending { it.optBoolean("pinned") }
            .filter { it.s("root_id") == d.root.s("id") }
            .forEach { row ->
                ListRow(
                    row.s("name"),
                    listOf(
                            row.s("id").take(8),
                            if (row.optBoolean("archived")) "Archived" else "",
                            if (row.optBoolean("pinned")) "Pinned" else "",
                        )
                        .filter { it.isNotEmpty() }
                        .joinToString(" · "),
                    row.s("id") == d.session.s("id"),
                ) {
                    if (!d.busy) {
                        d.select(d.workspace, d.root, row)
                        d.tab = "Chat"
                    }
                }
            }
        if (d.can("session_actions") && d.session.has("id"))
            Bar {
                listOf("pinned", "archived").forEach { flag ->
                    val set = !d.session.optBoolean(flag)
                    Confirm(d, if (set) "Mark $flag" else "Clear $flag") {
                        d.api.call(d.route, obj(flag to set), "PATCH")
                        d.refresh()
                    }
                }
            }
        if (d.can("create_sessions") && d.root.has("id")) {
            var name by remember { mutableStateOf("") }
            var model by remember { mutableStateOf("") }
            var histories by remember { mutableStateOf(emptyList<JSONObject>()) }
            val contextRoots = remember { mutableStateListOf<String>() }
            fun create(path: String? = null) =
                d.run {
                    val body =
                        d.ids()
                            .put("name", name.ifBlank { "Android session" })
                            .put("resume", path)
                            .put("context_root_ids", JSONArray(contextRoots))
                    if (model.isNotBlank()) body.put("model", model)
                    val s = d.api.call("sessions", body)
                    d.select(d.workspace, d.root, s)
                    d.tab = "Chat"
                    d.refresh()
                }
            d.workspace
                .rows("roots")
                .filter { it.s("id") != d.root.s("id") }
                .forEach {
                    val key = it.s("id")
                    Row {
                        Checkbox(
                            key in contextRoots,
                            { checked ->
                                if (checked) contextRoots.add(key) else contextRoots.remove(key)
                            },
                        )
                        Text("Include " + it.s("path"))
                    }
                }
            Heading("New session")
            Field("Session name", name) { name = it }
            Field("Provider/model (optional)", model) { model = it }
            Bar {
                Button({ create() }) { Text("Create") }
                TextButton({
                    d.run {
                        histories =
                            d.api.call("${d.base}/sessions?q=${Uri.encode(name)}").rows("sessions")
                    }
                }) {
                    Text("Find saved")
                }
            }
            histories.forEach {
                TextButton({ create(it.s("path")) }) { Text(it.s("name") + " " + it.s("path")) }
            }
        }
        if (d.can("create_workspaces")) {
            Spacer(Modifier.height(16.dp))
            WorkspaceEditor(d)
        }
    }
}

@Composable
fun Heading(title: String) {
    Text(
        title,
        Modifier.padding(top = 16.dp, bottom = 8.dp),
        style = MaterialTheme.typography.titleMedium,
        fontWeight = FontWeight.Bold,
    )
}

@Composable
fun ListRow(title: String, subtitle: String = "", active: Boolean = false, click: () -> Unit) {
    val palette = MaterialTheme.colorScheme
    Surface(
        onClick = click,
        modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp),
        shape = RoundedCornerShape(14.dp),
        color = if (active) palette.primaryContainer else palette.surfaceContainer,
        border = BorderStroke(1.dp, palette.outlineVariant),
    ) {
        Row(
            Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleSmall)
                if (subtitle.isNotBlank())
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = palette.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
            }
            Text("›", color = palette.primary, style = MaterialTheme.typography.titleLarge)
        }
    }
}
