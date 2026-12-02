package dev.omp.lan

import android.net.Uri
import android.widget.TextView
import androidx.activity.compose.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import io.noties.markwon.Markwon
import kotlinx.coroutines.*
import org.json.*
import org.jsoup.Jsoup

private fun prepareImage(
    resolver: android.content.ContentResolver,
    uri: Uri,
    limit: Int,
): JSONObject {
    var mime = resolver.getType(uri)
    if (mime !in listOf("image/jpeg", "image/png", "image/gif", "image/webp"))
        throw Failure(415, "Choose JPEG, PNG, GIF or WebP.")
    val buffer = java.io.ByteArrayOutputStream()
    resolver.openInputStream(uri)!!.use { stream ->
        val chunk = ByteArray(8192)
        while (buffer.size() <= limit) {
            val n = stream.read(chunk)
            if (n < 0) break
            buffer.write(chunk, 0, n)
        }
    }
    if (buffer.size() > limit) {
        val source = android.graphics.ImageDecoder.createSource(resolver, uri)
        val bitmap =
            android.graphics.ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                decoder.allocator = android.graphics.ImageDecoder.ALLOCATOR_SOFTWARE
                decoder.setTargetSampleSize(
                    kotlin.math.ceil(maxOf(info.size.width, info.size.height) / 1400.0).toInt()
                )
            }
        mime = "image/jpeg"
        for (quality in listOf(85, 65, 45, 25)) {
            buffer.reset()
            check(bitmap.compress(android.graphics.Bitmap.CompressFormat.JPEG, quality, buffer))
            if (buffer.size() <= limit) break
        }
        bitmap.recycle()
        if (buffer.size() > limit) throw Failure(413, "Reduce the image size or send fewer images.")
    }
    return obj(
        "type" to "image",
        "mimeType" to mime,
        "data" to java.util.Base64.getEncoder().encodeToString(buffer.toByteArray()),
    )
}

@Composable
fun Chat(d: Desk) {
    val peer = d.api
    val route = d.route
    var page by remember { mutableStateOf(obj()) }
    val messages = remember { mutableStateListOf<JSONObject>() }
    var result by remember { mutableStateOf("") }
    var reload by remember { mutableIntStateOf(0) }
    val list = rememberLazyListState()
    LaunchedEffect(reload) {
        var after = "0"
        var epoch = ""
        var restore = true
        var request = ""
        var next = ""
        val snapshot = mutableListOf<JSONObject>()
        while (isActive) {
            try {
                val filter = if (epoch.isEmpty()) "" else "&epoch=$epoch"
                val p = peer.call("$route/events?after=$after$filter")
                val attached = p.optBoolean("attached")
                if (
                    epoch != p.s("epoch") ||
                        p.optBoolean("gap") ||
                        page.optBoolean("attached") != attached
                ) {
                    messages.clear()
                    request = ""
                    restore = true
                }
                if (page.s("status") == "working" && p.s("status") != "working") restore = true
                page = p
                epoch = p.s("epoch")
                after = p.s("cursor")
                for (row in p.rows("events")) {
                    val event = row.getJSONObject("event")
                    val type = event.s("type")
                    val command = event.s("command")
                    val data = event.optJSONObject("data")
                    when {
                        type in listOf("message_start", "message_update", "message_end") -> {
                            val m = event.optJSONObject("message") ?: continue
                            if (
                                type != "message_start" &&
                                    messages.lastOrNull()?.s("role") == m.s("role")
                            )
                                messages.removeAt(messages.lastIndex)
                            messages.add(m)
                        }
                        type == "session_settled" || command == "navigate_tree" -> restore = true
                        request.isNotEmpty() && event.s("id") == "view-history:$request" -> {
                            request = ""
                            if (data == null || !event.optBoolean("success", true)) {
                                next = ""
                                snapshot.clear()
                                restore = p.s("status") != "working"
                            } else {
                                snapshot.addAll(data.rows("messages"))
                                next = data.s("nextCursor")
                                if (next.isEmpty()) {
                                    messages.clear()
                                    messages.addAll(snapshot)
                                }
                            }
                        }
                        type in listOf("queue_update", "subagent_progress", "subagent_lifecycle") ||
                            command.contains("subagent") ||
                            command in
                                listOf(
                                    "mcp_check",
                                    "get_tree",
                                    "get_entries",
                                    "get_available_models",
                                    "get_session_stats",
                                    "get_available_commands",
                                    "get_available_thinking_levels",
                                    "compact",
                                ) -> result = event.toString(2)
                        event.s("id").startsWith("view-history:") -> Unit
                        type == "extension_ui_request" && event.s("method") == "notify" ->
                            result = event.s("message")
                        event.s("error").isNotEmpty() -> result = "OMP · " + event.s("error")
                    }
                }
                if (restore) {
                    snapshot.clear()
                    next = ""
                    request = ""
                    if (!attached && p.optBoolean("has_saved_history")) {
                        do {
                            val saved =
                                peer.call(
                                    "$route/saved-history",
                                    obj("limit" to 128, "cursor" to next.ifEmpty { null }),
                                )
                            snapshot.addAll(saved.rows("messages"))
                            next = saved.s("nextCursor")
                        } while (next.isNotEmpty())
                        messages.clear()
                        messages.addAll(snapshot)
                    }
                }
                if (attached && (restore || next.isNotEmpty()) && request.isEmpty()) {
                    request = id()
                    peer.call(
                        "$route/history-page",
                        obj("id" to request, "limit" to 128, "cursor" to next.ifEmpty { null }),
                    )
                }
                restore = false
            } catch (e: Exception) {
                if (d.host === peer) d.network = d.explain(e)
                restore = true
                delay(1500)
            }
            delay(450)
        }
    }
    val pending = page.rows("pending")
    val allowed =
        d.can("session_actions") &&
            page.has("attached") &&
            page.s("execution_block").isEmpty() &&
            !d.session.optBoolean("archived")
    var controls by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val markdown = remember { Markwon.create(context) }
    var mode by remember { mutableStateOf("prompt") }
    val images = d.images
    val attach =
        rememberLauncherForActivityResult(
            androidx.activity.result.contract.ActivityResultContracts.GetMultipleContents()
        ) { uris ->
            if (uris.isNotEmpty())
                d.run {
                    if (uris.size > 4) throw Failure(413, "Choose up to four images.")
                    val prepared =
                        withContext(Dispatchers.IO) {
                            uris.map { uri ->
                                prepareImage(context.contentResolver, uri, 680 * 1024 / uris.size)
                            }
                        }
                    if (d.host === peer && route == d.route) {
                        images.clear()
                        images.addAll(prepared)
                    }
                }
        }

    val palette = MaterialTheme.colorScheme
    val keyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    val typing = WindowInsets.ime.getBottom(androidx.compose.ui.platform.LocalDensity.current) > 0
    val small = androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp < 500
    var composing by remember { mutableStateOf(false) }
    LaunchedEffect(messages.size, pending.size) {
        if (messages.isNotEmpty() || pending.isNotEmpty()) list.scrollToItem(0)
    }
    Column(Modifier.fillMaxSize()) {
        if (!typing)
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                val status = page.s("status")
                Text(
                    if (pending.isNotEmpty()) "Needs reply"
                    else status.replaceFirstChar { it.uppercase() },
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.labelLarge,
                    color = palette.primary,
                )
                TextButton({ reload++ }) { Text("History") }
                if (allowed) {
                    TextButton({ controls = true }) { Text("Controls") }
                    if (page.optBoolean("attached") && status == "working")
                        TextButton({ d.run { d.action("abort") } }) {
                            Text("Stop", color = palette.error)
                        }
                }
            }
        val reason = page.s("execution_block").ifEmpty { page.s("interruption_reason") }
        if (reason.isNotEmpty()) Text(reason.replace("_", " "), color = palette.error)
        LazyColumn(
            modifier = Modifier.weight(1f),
            state = list,
            reverseLayout = true,
            verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.Top),
            contentPadding = PaddingValues(vertical = if (small && typing) 0.dp else 8.dp),
        ) {
            item(key = "pending") {
                if (messages.isEmpty() && pending.isEmpty() && page.has("attached") && !typing) {
                    Text("No messages yet", color = palette.onSurfaceVariant)
                }
                pending.forEach {
                    key(it.s("id")) {
                        Surface(
                            shape = RoundedCornerShape(16.dp),
                            color = palette.surfaceContainer,
                            border = BorderStroke(1.dp, palette.primary),
                        ) {
                            Column(
                                Modifier.fillMaxWidth()
                                    .padding(
                                        horizontal = 14.dp,
                                        vertical = if (small) 0.dp else 14.dp,
                                    ),
                                verticalArrangement =
                                    Arrangement.spacedBy(if (small) 0.dp else 6.dp),
                            ) {
                                if (!small)
                                    Text(
                                        "Request from OMP",
                                        style = MaterialTheme.typography.labelLarge,
                                        color = palette.primary,
                                    )
                                DialogFields(d, it, allowed)
                            }
                        }
                    }
                }
            }
            if (result.isNotEmpty()) item { Read(result) }
            items(messages.asReversed()) { m -> MessageCard(m, markdown) }
        }
        if (allowed && (pending.isEmpty() || !typing || composing)) {
            val options: @Composable () -> Unit = {
                val modes = listOf("prompt", "steer", "follow_up")
                val names = listOf("Prompt", "Steer", "Follow up")
                Pick(names[modes.indexOf(mode)], names) { mode = modes[it] }
                TextButton({ if (images.isEmpty()) attach.launch("image/*") else images.clear() }) {
                    Text(if (images.isEmpty()) "Images" else "Remove ${images.size}")
                }
            }
            HorizontalDivider(color = palette.outlineVariant)
            Row(
                Modifier.fillMaxWidth().padding(vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(Modifier.weight(1f).onFocusChanged { composing = it.hasFocus }) {
                    Field(
                        "Message",
                        d.draft,
                        lines = if (small) 3 else 4,
                        minLines = if (small && typing) 3 else 1,
                    ) {
                        d.draft = it
                    }
                }
                if (small) options()
                Button(
                    {
                        val message = d.draft
                        if (message.isNotBlank())
                            d.run {
                                val body = obj("message" to message)
                                if (images.isNotEmpty())
                                    body.put("images", JSONArray(images.toList()))
                                keyboard?.hide()
                                d.action(mode, body)
                                if (d.draft == message) d.draft = ""
                                images.clear()
                            }
                    },
                    enabled = !d.busy && d.draft.isNotBlank(),
                ) {
                    Text("Send")
                }
            }
            if (!small) Bar { options() }
        }
    }
    if (controls && allowed)
        AlertDialog(
            onDismissRequest = { controls = false },
            title = { Text("Session controls") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    Controls(d)
                    if (result.isNotEmpty()) Read(result)
                }
            },
            confirmButton = { TextButton({ controls = false }) { Text("Done") } },
        )
}

@Composable
private fun MessageCard(m: JSONObject, markdown: Markwon) {
    val palette = MaterialTheme.colorScheme
    val role = m.s("role")
    var expand by remember(m.s("timestamp"), role) { mutableStateOf(false) }
    val parts = remember(m) { m.rows("content") }
    val details = parts.filter { it.s("type") !in listOf("text", "image") }
    val text =
        parts
            .mapNotNull {
                when (it.s("type")) {
                    "image" -> "[Image]"
                    "text" -> it.s("text")
                    else -> null
                }
            }
            .joinToString("\n")
            .ifEmpty { if (parts.isEmpty()) m.s("content").ifEmpty { m.s("files") } else "" }
    val tool = role == "toolResult" || role == "fileMention"
    val label =
        when (role) {
            "user" -> "You"
            "assistant" -> "OMP"
            "toolResult" -> "Tool result · " + m.s("toolName")
            "fileMention" -> "Referenced files"
            else -> role
        }
    val collapsible = tool || details.isNotEmpty()
    val summary = details.joinToString(", ") { it.s("name").ifEmpty { it.s("type") } }
    val heading = if (summary.isBlank()) label else "$label · $summary"
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = if (role == "user") palette.primaryContainer else palette.surfaceContainer,
    ) {
        Column(Modifier.padding(horizontal = 14.dp, vertical = if (collapsible) 0.dp else 12.dp)) {
            Row(
                Modifier.fillMaxWidth()
                    .then(
                        if (collapsible)
                            Modifier.heightIn(min = 48.dp).clickable { expand = !expand }
                        else Modifier
                    ),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    heading,
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.Bold,
                    color = palette.primary,
                )
                if (collapsible)
                    Text(
                        if (expand) "Hide ▴" else "Details ▾",
                        style = MaterialTheme.typography.labelMedium,
                        color = palette.onSurfaceVariant,
                    )
            }
            if (text.isNotEmpty() && (!tool || expand))
                AndroidView(
                    modifier =
                        Modifier.fillMaxWidth()
                            .padding(top = 4.dp, bottom = if (collapsible) 12.dp else 0.dp),
                    factory = {
                        TextView(it).apply {
                            setTextIsSelectable(true)
                            textSize = 16f
                            setLineSpacing(0f, 1.12f)
                        }
                    },
                    update = { view ->
                        view.setTextColor(palette.onSurface.toArgb())
                        if (view.tag != text) {
                            view.tag = text
                            view.text =
                                if (role == "assistant" && text.length < 131072)
                                    markdown.toMarkdown(text)
                                else text
                        }
                    },
                )
            if (expand)
                details.forEach {
                    Read(
                        it.s("thinking").ifEmpty {
                            it.optJSONObject("arguments")?.toString(2) ?: it.toString(2)
                        }
                    )
                    Spacer(Modifier.height(12.dp))
                }
            if (m.s("errorMessage").isNotEmpty()) Text(m.s("errorMessage"), color = palette.error)
        }
    }
}

@Composable
fun Controls(d: Desk) {
    val operations =
        listOf(
            "get_state",
            "detach",
            "resume",
            "compact",
            "get_commands",
            "get_session_stats",
            "get_thinking_levels",
            "set_subagent_subscription",
            "abort_and_deliver_queue",
            "remove_queued_message",
            "promote_queued_message",
            "get_available_models",
            "set_model",
            "set_thinking_level",
            "set_session_name",
            "get_entries",
            "get_tree",
            "fork",
            "navigate_tree",
            "mcp_check",
            "get_subagents",
            "get_subagent_messages",
            "steer_subagent",
            "cancel_subagent",
        )
    var op by remember { mutableStateOf(operations.first()) }
    fun label(operation: String) =
        when (operation) {
            "get_state" -> "Attach or read state"
            "resume" -> "Continue or retry turn"
            "mcp_check" -> "Test MCP connection"
            "navigate_tree" -> "Navigate history tree"
            else -> operation.replace("_", " ").replaceFirstChar { it.uppercase() }
        }
    Pick(label(op), operations.map(::label)) { op = operations[it] }
    val fields =
        when (op) {
            "set_model" -> "provider modelId"
            "set_thinking_level",
            "set_subagent_subscription" -> "level"
            "compact" -> "customInstructions"
            "set_session_name" -> "name"
            "mcp_check" -> "server"
            "remove_queued_message" -> "queue message"
            "promote_queued_message" -> "message"
            "steer_subagent" -> "subagentId message"
            "cancel_subagent" -> "subagentId"
            "get_subagent_messages" -> "subagentId fromByte"
            "navigate_tree",
            "fork" -> "entryId"
            else -> ""
        }
    val data = remember(op) { mutableStateMapOf<String, String>() }
    if (fields.isNotEmpty())
        fields.split(" ").forEach { Field(it, data[it].orEmpty()) { v -> data[it] = v } }
    Confirm(d, label(op), data.values.joinToString(" · ")) {
        val payload = JSONObject(data.toMap())
        data["fromByte"]?.let { payload.put("fromByte", it.toLong()) }
        if (op == "detach") d.api.call("${d.route}/detach", obj()) else d.action(op, payload)
    }
    val context = LocalContext.current
    val export =
        rememberLauncherForActivityResult(
            androidx.activity.result.contract.ActivityResultContracts.CreateDocument("text/html")
        ) { uri ->
            if (uri != null)
                d.run {
                    val peer = d.api
                    val document = peer.call("${d.route}/export", obj())
                    if (peer === d.host)
                        withContext(Dispatchers.IO) {
                            context.contentResolver
                                .openOutputStream(uri, "wt")!!
                                .bufferedWriter()
                                .use { it.write(document.getString("html")) }
                        }
                }
        }
    var revision by remember { mutableStateOf<Any?>(null) }
    Bar {
        Confirm(d, "Load draft", "Replace local text") {
            val peer = d.api
            val saved = peer.call("${d.route}/draft")
            if (peer === d.host) {
                d.draft = saved.s("text")
                revision = saved.opt("revision")
            }
        }
        Confirm(d, "Save draft") {
            val saved =
                d.api.call(
                    "${d.route}/draft",
                    obj("text" to d.draft, "expected" to (revision ?: 0)),
                    "PATCH",
                )
            revision = saved.opt("revision")
        }
        TextButton({ export.launch("OMP.html") }) { Text("Export HTML") }
    }
}

@Composable
fun DialogFields(d: Desk, p: JSONObject, allowed: Boolean) {
    val title = (p.s("title") + " " + p.s("message")).trim()
    if (title.isNotEmpty()) Text(title, style = MaterialTheme.typography.titleMedium)
    if (!allowed) return
    var sent by remember { mutableStateOf(false) }
    fun reply(body: JSONObject) =
        d.run {
            if (!sent) {
                d.action("extension_ui_response", body.put("id", p.s("id")))
                sent = true
            }
        }
    val form = remember { Jsoup.parse(p.s("html")) }
    val fields = remember {
        form.select("input[name],textarea[name],select[name]").filter { !it.hasAttr("disabled") }
    }
    val values = remember {
        mutableStateMapOf<Int, String>().apply {
            fields.forEachIndexed { i, f ->
                if (f.attr("type") !in listOf("radio", "checkbox") || f.hasAttr("checked"))
                    put(
                        i,
                        f.`val`().ifEmpty {
                            f.selectFirst("option[selected],option")?.let {
                                it.attr("value").ifEmpty { it.text() }
                            } ?: ""
                        },
                    )
            }
        }
    }
    val answers = remember { mutableStateMapOf<String, List<String>>() }
    var value by remember { mutableStateOf(p.s("prefill")) }
    val method = p.s("method")
    when (method) {
        "confirm" -> TextButton({ reply(obj("confirmed" to false)) }) { Text("Decline") }
        "select" -> {
            val choices = p.rows("options").map { it.s("label") }
            Pick(value.ifEmpty { "Choose" }, choices) { value = choices[it] }
        }
        "ask" ->
            p.rows("questions").forEach { q ->
                val key = q.s("id")
                Text(q.s("question"))
                q.rows("options").forEach {
                    val label = it.s("label")
                    val selected = answers[key].orEmpty()
                    Row {
                        Checkbox(
                            label in selected,
                            { checked ->
                                answers[key] =
                                    if (!checked) selected - label
                                    else if (q.optBoolean("multi")) selected + label
                                    else listOf(label)
                            },
                        )
                        Text(label)
                    }
                }
            }
        "form" -> {
            Text(form.text())
            fields.forEachIndexed { i, field ->
                val name = field.attr("name")
                val choices = field.select("option").map { it.attr("value").ifEmpty { it.text() } }
                val current = values[i].orEmpty()
                val type = field.attr("type")
                when {
                    type == "hidden" -> Unit
                    field.hasAttr("readonly") -> Text("$name · $current")
                    type == "radio" || type == "checkbox" ->
                        Row {
                            Checkbox(
                                values.containsKey(i),
                                { checked ->
                                    if (type == "radio")
                                        fields.forEachIndexed { j, f ->
                                            if (f.attr("name") == name) values.remove(j)
                                        }
                                    if (checked) values[i] = field.attr("value").ifEmpty { "on" }
                                    else values.remove(i)
                                },
                            )
                            Text(name + " " + field.attr("value"))
                        }
                    choices.isEmpty() -> Field(name, current, type == "password") { values[i] = it }
                    else -> Pick("$name · $current", choices) { values[i] = choices[it] }
                }
            }
        }
        else ->
            Field(p.s("placeholder").ifEmpty { "Response" }, value, p.optBoolean("secret")) {
                value = it
            }
    }
    Bar {
        Button(
            {
                reply(
                    when (method) {
                        "confirm" -> obj("confirmed" to true)
                        "form" -> {
                            val data = obj()
                            for ((i, f) in fields.withIndex()) {
                                val field = values[i].orEmpty()
                                val name = f.attr("name")
                                val number = field.toDoubleOrNull()
                                val missing =
                                    f.hasAttr("required") &&
                                        field.isBlank() &&
                                        !(f.attr("type") == "radio" &&
                                            values.keys.any { fields[it].attr("name") == name })
                                val invalid =
                                    f.attr("type") == "number" &&
                                        field.isNotEmpty() &&
                                        (number == null ||
                                            !number.isFinite() ||
                                            number <
                                                (f.attr("min").toDoubleOrNull()
                                                    ?: Double.NEGATIVE_INFINITY) ||
                                            number >
                                                (f.attr("max").toDoubleOrNull()
                                                    ?: Double.POSITIVE_INFINITY))
                                if (missing || invalid) {
                                    d.error = "Check the value for $name"
                                    return@Button
                                }
                                if (values.containsKey(i)) data.accumulate(name, field)
                            }
                            obj("data" to data)
                        }
                        "ask" ->
                            obj(
                                "answers" to
                                    JSONArray(
                                        p.rows("questions").map {
                                            obj(
                                                "id" to it.s("id"),
                                                "selectedOptions" to
                                                    JSONArray(answers[it.s("id")].orEmpty()),
                                            )
                                        }
                                    )
                            )
                        else -> obj("value" to value)
                    }
                )
            },
            enabled = !sent && !d.busy,
        ) {
            Text("Reply")
        }
        TextButton({ reply(obj("cancelled" to true)) }) { Text("Cancel") }
    }
}
