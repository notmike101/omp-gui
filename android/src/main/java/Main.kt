@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package dev.omp.lan

import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.compose.*
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.painterResource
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
            val dark = isSystemInDarkTheme()
            val colors =
                when {
                    android.os.Build.VERSION.SDK_INT >= 31 && dark -> dynamicDarkColorScheme(this)
                    android.os.Build.VERSION.SDK_INT >= 31 -> dynamicLightColorScheme(this)
                    dark -> darkColorScheme()
                    else -> lightColorScheme()
                }
            LaunchedEffect(dark) { enableEdgeToEdge() }
            MaterialTheme(colorScheme = colors) { Surface(Modifier.fillMaxSize()) { App() } }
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
        AssistChip(
            onClick = { open = true },
            label = { Text(label, maxLines = 2) },
            trailingIcon = { Symbol(R.drawable.expand_more) },
        )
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
    Column(Modifier.safeDrawingPadding().imePadding()) {
        val warning = if (peer == null) d.error else d.network.ifEmpty { d.error }
        if (warning.isNotEmpty())
            Text(
                warning,
                Modifier.fillMaxWidth()
                    .background(MaterialTheme.colorScheme.errorContainer)
                    .clickable { d.error = "" }
                    .padding(12.dp),
                color = MaterialTheme.colorScheme.onErrorContainer,
                maxLines = 3,
            )
        if (d.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (peer == null) {
            var link by remember { mutableStateOf("") }
            val scan =
                rememberLauncherForActivityResult(ScanContract()) { it.contents?.let { link = it } }
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp),
                verticalArrangement = Arrangement.spacedBy(20.dp, Alignment.CenterVertically),
            ) {
                Surface(
                    shape = MaterialTheme.shapes.extraLarge,
                    color = MaterialTheme.colorScheme.primaryContainer,
                ) {
                    Symbol(R.drawable.devices, modifier = Modifier.padding(20.dp).size(36.dp))
                }
                Text("Connect to OMP", style = MaterialTheme.typography.headlineLarge)
                Text(
                    "On Windows, open Host → Pair a device. Scan the QR code or paste the invitation below.",
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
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
                        Symbol(R.drawable.qr_code_scanner, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Scan QR")
                    }
                }
            }
        } else if (!d.device.has("id")) {
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp),
                verticalArrangement = Arrangement.spacedBy(20.dp, Alignment.CenterVertically),
            ) {
                Text(
                    if (code.isEmpty()) "Connecting…" else "Approve on Windows",
                    style = MaterialTheme.typography.headlineLarge,
                )
                Text(peer.origin)
                if (code.isEmpty()) LinearProgressIndicator(Modifier.fillMaxWidth())
                else
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer,
                        shape = MaterialTheme.shapes.large,
                    ) {
                        Text(
                            code,
                            Modifier.padding(20.dp),
                            style = MaterialTheme.typography.headlineLarge,
                        )
                    }
                TextButton({ d.clear("") }) { Text("Forget connection") }
            }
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
                val typing =
                    WindowInsets.ime.getBottom(androidx.compose.ui.platform.LocalDensity.current) >
                        0
                val wide = LocalConfiguration.current.screenWidthDp >= 600
                val destinations =
                    listOf("Sessions", "Chat", "Files").filter { it in tabs } + "More"
                var more by remember { mutableStateOf(false) }
                fun choose(name: String) {
                    if (!d.busy) {
                        more = name == "More"
                        if (!more) d.tab = name
                    }
                }
                val active = if (title in destinations) title else "More"
                if (more)
                    ModalBottomSheet(
                        onDismissRequest = { more = false },
                        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
                    ) {
                        Column(
                            Modifier.verticalScroll(rememberScrollState()).padding(bottom = 16.dp)
                        ) {
                            tabs
                                .filter { it !in destinations }
                                .forEach { name ->
                                    ListItem(
                                        headlineContent = { Text(name) },
                                        leadingContent = { Symbol(destinationIcon(name)) },
                                        colors =
                                            ListItemDefaults.colors(
                                                containerColor = Color.Transparent
                                            ),
                                        modifier = Modifier.clickable { choose(name) },
                                    )
                                }
                        }
                    }
                Row(Modifier.weight(1f)) {
                    if (wide && !typing)
                        NavigationRail(windowInsets = WindowInsets(0)) {
                            Column(Modifier.verticalScroll(rememberScrollState())) {
                                destinations.forEach { name ->
                                    NavigationRailItem(
                                        active == name,
                                        { choose(name) },
                                        icon = { Symbol(destinationIcon(name)) },
                                        label = { Text(name) },
                                    )
                                }
                            }
                        }
                    Column(Modifier.weight(1f)) {
                        if (title != "Chat") AppBar(d, title)
                        Box(
                            Modifier.fillMaxSize()
                                .padding(horizontal = if (title == "Chat") 0.dp else 16.dp)
                        ) {
                            BackHandler(d.tab != "Chat" && d.can("view")) {
                                if (!d.busy) d.tab = "Chat"
                            }
                            key(d.base, d.route) {
                                when {
                                    d.tab == "Device" ->
                                        Column(Modifier.verticalScroll(rememberScrollState())) {
                                            Heading(d.device.s("name"))
                                            Text(
                                                "Access expires in " +
                                                    (d.device.optLong("expires_in") / 60) +
                                                    " minutes"
                                            )
                                            Heading("Permissions")
                                            d.device.rows("scopes").forEach {
                                                ListItem(
                                                    headlineContent = {
                                                        Text(
                                                            it.s("label")
                                                                .replace("_", " ")
                                                                .replaceFirstChar { c ->
                                                                    c.uppercase()
                                                                }
                                                        )
                                                    },
                                                    leadingContent = {
                                                        Symbol(R.drawable.check_circle)
                                                    },
                                                )
                                            }
                                            Button({
                                                d.run {
                                                    peer.call("remote/me", null, "DELETE")
                                                    d.clear("")
                                                }
                                            }) {
                                                Text("Sign out")
                                            }
                                            TextButton({ if (!d.busy) d.clear("") }) {
                                                Text("Forget locally")
                                            }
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
                if (!wide && !typing)
                    NavigationBar(windowInsets = WindowInsets(0)) {
                        destinations.forEach { name ->
                            NavigationBarItem(
                                active == name,
                                { choose(name) },
                                icon = { Symbol(destinationIcon(name)) },
                                label = { Text(name) },
                            )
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
    var sheet by remember { mutableStateOf("") }
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            Bar {
                Pick("Workspace", d.workspaces.map { it.s("project") + " / " + it.s("name") }) {
                    if (!d.busy) d.select(d.workspaces[it])
                }
                val roots = d.workspace.rows("roots")
                Pick("Root", roots.map { it.s("path") }) {
                    if (!d.busy) d.select(d.workspace, roots[it])
                }
                IconButton({ d.run { d.refresh() } }) { Symbol(R.drawable.refresh, "Refresh") }
                if (d.can("create_workspaces") || d.can("session_actions"))
                    IconButton({ sheet = "Workspace options" }) {
                        Symbol(R.drawable.more_vert, "Workspace options")
                    }
            }
            if (d.sessions.none { it.s("root_id") == d.root.s("id") })
                Text("No sessions in this root", Modifier.padding(vertical = 24.dp))
            else Heading(d.workspace.s("project"))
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
                                row.s("model").ifEmpty { row.s("id").take(8) },
                                if (row.optBoolean("archived")) "Archived" else "",
                                if (row.optBoolean("pinned")) "Pinned" else "",
                            )
                            .filter { it.isNotEmpty() }
                            .joinToString(" · "),
                        row.s("id") == d.session.s("id"),
                        R.drawable.chat_bubble,
                    ) {
                        if (!d.busy) {
                            d.select(d.workspace, d.root, row)
                            d.tab = "Chat"
                        }
                    }
                }

            Spacer(Modifier.height(88.dp))
        }
        if (d.can("create_sessions") && d.root.has("id"))
            ExtendedFloatingActionButton(
                onClick = { sheet = "New session" },
                icon = { Symbol(R.drawable.add, "New session") },
                text = { Text("New session") },
                modifier = Modifier.align(Alignment.BottomEnd).padding(bottom = 16.dp),
            )
    }
    if (sheet.isNotEmpty())
        ModalBottomSheet(
            onDismissRequest = { sheet = "" },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        ) {
            Column(
                Modifier.verticalScroll(rememberScrollState())
                    .padding(start = 24.dp, end = 24.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(sheet, style = MaterialTheme.typography.headlineSmall)
                Text(d.root.s("path"), style = MaterialTheme.typography.bodyMedium)
                if (d.error.isNotBlank()) Text(d.error, color = MaterialTheme.colorScheme.error)
                if (sheet == "Workspace options") {
                    if (d.can("create_workspaces")) WorkspaceEditor(d)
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
                } else {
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
                                        if (checked) contextRoots.add(key)
                                        else contextRoots.remove(key)
                                    },
                                )
                                Text("Include " + it.s("path"))
                            }
                        }

                    Field("Session name", name) { name = it }
                    Field("Provider/model (optional)", model) { model = it }
                    Bar {
                        Button({ create() }) { Text("Create") }
                        TextButton({
                            d.run {
                                histories =
                                    d.api
                                        .call("${d.base}/sessions?q=${Uri.encode(name)}")
                                        .rows("sessions")
                            }
                        }) {
                            Text("Find saved")
                        }
                    }
                    histories.forEach {
                        TextButton({ create(it.s("path")) }) {
                            Text(it.s("name") + " " + it.s("path"))
                        }
                    }
                }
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
fun ListRow(
    title: String,
    subtitle: String = "",
    active: Boolean = false,
    icon: Int? = null,
    click: () -> Unit,
) {
    val palette = MaterialTheme.colorScheme
    ListItem(
        modifier = Modifier.clip(MaterialTheme.shapes.large).clickable(onClick = click),
        leadingContent =
            if (icon == null) null
            else {
                { Symbol(icon) }
            },
        headlineContent = { Text(title) },
        supportingContent =
            if (subtitle.isBlank()) null
            else {
                { Text(subtitle, maxLines = 2, overflow = TextOverflow.Ellipsis) }
            },
        trailingContent = {
            Symbol(if (active) R.drawable.check_circle else R.drawable.keyboard_arrow_right)
        },
        colors =
            ListItemDefaults.colors(
                containerColor = if (active) palette.secondaryContainer else palette.surface
            ),
    )
    if (icon == null) HorizontalDivider(color = palette.outlineVariant)
}

@Composable
fun Symbol(icon: Int, description: String? = null, modifier: Modifier = Modifier) {
    Icon(painterResource(icon), description, modifier)
}

fun destinationIcon(name: String) =
    when (name) {
        "Sessions" -> R.drawable.forum
        "Chat" -> R.drawable.chat_bubble
        "Files" -> R.drawable.folder
        "Terminal" -> R.drawable.terminal
        "Review" -> R.drawable.difference
        "Worktrees" -> R.drawable.account_tree
        "Device" -> R.drawable.devices
        "Manage" -> R.drawable.tune
        else -> R.drawable.grid_view
    }

@Composable
fun AppBar(d: Desk, title: String, actions: @Composable RowScope.() -> Unit = {}) {
    var details by remember { mutableStateOf(false) }
    val palette = MaterialTheme.colorScheme
    val host = d.api.origin.removePrefix("https://")
    val context =
        listOf(host, d.workspace.s("name"), d.root.s("path").substringAfterLast('\\'))
            .filter { it.isNotEmpty() }
            .joinToString(" · ")
    val compact =
        LocalConfiguration.current.screenHeightDp < 500 &&
            WindowInsets.ime.getBottom(androidx.compose.ui.platform.LocalDensity.current) > 0
    if (compact)
        Text(
            "$title · $context",
            Modifier.clickable { details = true }.padding(horizontal = 16.dp),
            style = MaterialTheme.typography.labelMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    else
        TopAppBar(
            windowInsets = WindowInsets(0),
            title = {
                Column(Modifier.clickable { details = true }) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            title,
                            Modifier.weight(1f, fill = false),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Symbol(R.drawable.expand_more, "Connection details")
                    }
                    Text(
                        context,
                        color = palette.onSurfaceVariant,
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            },
            actions = actions,
        )
    if (details)
        ModalBottomSheet(
            onDismissRequest = { details = false },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        ) {
            Column(
                Modifier.verticalScroll(rememberScrollState())
                    .padding(start = 24.dp, end = 24.dp, bottom = 24.dp)
            ) {
                Text("Current connection", style = MaterialTheme.typography.headlineSmall)
                listOf(
                        "Host" to d.api.origin,
                        "Workspace" to d.workspace.s("project") + " / " + d.workspace.s("name"),
                        "Root" to d.root.s("path"),
                        "Session" to d.session.s("name"),
                        "Session ID" to d.session.s("id"),
                    )
                    .filter { it.second.isNotBlank() }
                    .forEach { (label, value) ->
                        Spacer(Modifier.height(16.dp))
                        Text(
                            label,
                            style = MaterialTheme.typography.labelMedium,
                            color = palette.primary,
                        )
                        SelectionContainer { Text(value) }
                    }
                Spacer(Modifier.height(20.dp))
                if (d.can("view"))
                    Button(
                        {
                            details = false
                            d.tab = "Sessions"
                        },
                        enabled = !d.busy,
                    ) {
                        Text("Change session")
                    }
            }
        }
}
