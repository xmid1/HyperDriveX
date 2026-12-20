package com.hyperdrive.mobile

import android.Manifest
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PersistableBundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.roundToInt

private val LightColors = lightColorScheme(
    primary = Color(0xFF00695C),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFB2DFDB),
    onPrimaryContainer = Color(0xFF00251F),
    secondary = Color(0xFF4A635F),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFCCE8E2),
    onSecondaryContainer = Color(0xFF06201C),
    tertiary = Color(0xFF8A5A00),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFFFDEA8),
    onTertiaryContainer = Color(0xFF2B1700),
    background = Color(0xFFF1F7F5),
    onBackground = Color(0xFF0C1513),
    surface = Color(0xFFFBFEFC),
    onSurface = Color(0xFF0C1513),
    surfaceVariant = Color(0xFFD9E5E0),
    onSurfaceVariant = Color(0xFF3D4945),
    outline = Color(0xFF6B7A75),
    outlineVariant = Color(0xFFBCC9C4),
    error = Color(0xFFBA1A1A),
    onError = Color.White,
    errorContainer = Color(0xFFFFDAD6),
    onErrorContainer = Color(0xFF410002),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFF62E3CF),
    onPrimary = Color(0xFF003730),
    primaryContainer = Color(0xFF005048),
    onPrimaryContainer = Color(0xFF9EF5E4),
    secondary = Color(0xFFB1CCC6),
    onSecondary = Color(0xFF1C3531),
    secondaryContainer = Color(0xFF334B47),
    onSecondaryContainer = Color(0xFFCCE8E2),
    tertiary = Color(0xFFFFC46B),
    onTertiary = Color(0xFF452B00),
    tertiaryContainer = Color(0xFF5E3D00),
    onTertiaryContainer = Color(0xFFFFDEA8),
    background = Color(0xFF07110F),
    onBackground = Color(0xFFE2ECE8),
    surface = Color(0xFF0E1B18),
    onSurface = Color(0xFFE2ECE8),
    surfaceVariant = Color(0xFF2C3D38),
    onSurfaceVariant = Color(0xFFBECCC7),
    outline = Color(0xFF889791),
    outlineVariant = Color(0xFF3C4D48),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF690005),
    errorContainer = Color(0xFF93000A),
    onErrorContainer = Color(0xFFFFDAD6),
)

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            MaterialTheme(
                colorScheme = if (isSystemInDarkTheme()) DarkColors else LightColors,
            ) {
                Surface(
                    modifier = Modifier.fillMaxSize(),
                    color = MaterialTheme.colorScheme.background,
                ) {
                    HyperDriveScreen()
                }
            }
        }
    }
}

private data class CapacityPreset(
    val value: String,
    val unit: CapacityUnit,
) {
    val label: String = "$value ${unit.label}"
    val blocks: Long = Capacity.parse(value, unit).blocks ?: 0L
}

private val CAPACITY_PRESETS = listOf(
    CapacityPreset("10", CapacityUnit.GB),
    CapacityPreset("30", CapacityUnit.GB),
    CapacityPreset("64", CapacityUnit.GB),
    CapacityPreset("128", CapacityUnit.GB),
)

private fun copyPairingCode(context: Context, code: String) {
    val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return
    val clip = ClipData.newPlainText("HyperDrive pairing code", code)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        val extras = PersistableBundle()
        extras.putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
        clip.description.extras = extras
    }
    clipboard.setPrimaryClip(clip)
}

@Composable
private fun HyperDriveScreen() {
    val context = LocalContext.current
    var binder by remember { mutableStateOf<HyperDriveService.LocalBinder?>(null) }
    var snapshot by remember { mutableStateOf(HostSnapshot()) }
    var capacityText by rememberSaveable { mutableStateOf("10") }
    var capacityUnitName by rememberSaveable { mutableStateOf(CapacityUnit.GB.name) }
    var readOnly by rememberSaveable { mutableStateOf(false) }
    var allowTrim by rememberSaveable { mutableStateOf(true) }
    var showEraseDialog by remember { mutableStateOf(false) }
    var showForgetDialog by remember { mutableStateOf(false) }
    val localAddresses = remember { NetworkAddresses.localIpv4() }
    var advertisedHost by rememberSaveable {
        mutableStateOf(localAddresses.firstOrNull().orEmpty())
    }

    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    val worker = remember {
        Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "hyperdrive-ui-worker").apply { isDaemon = true }
        }
    }
    val pollInFlight = remember { AtomicBoolean(false) }

    val capacityUnit = CapacityUnit.entries.firstOrNull { it.name == capacityUnitName } ?: CapacityUnit.GB
    val capacityResult = remember(capacityText, capacityUnit) {
        Capacity.parse(capacityText, capacityUnit)
    }
    val capacityBlocks = capacityResult.blocks

    DisposableEffect(Unit) {
        onDispose {
            worker.shutdownNow()
        }
    }

    DisposableEffect(context) {
        var bound = false
        val connection = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
                binder = service as? HyperDriveService.LocalBinder
            }

            override fun onServiceDisconnected(name: ComponentName?) {
                binder = null
            }
        }
        bound = context.bindService(
            Intent(context, HyperDriveService::class.java),
            connection,
            Context.BIND_AUTO_CREATE,
        )
        onDispose {
            if (bound) {
                try {
                    context.unbindService(connection)
                } catch (_: IllegalArgumentException) {
                }
            }
            binder = null
        }
    }

    DisposableEffect(binder) {
        val activeBinder = binder
        val disposed = AtomicBoolean(false)
        val poller = object : Runnable {
            override fun run() {
                if (disposed.get()) {
                    return
                }
                mainHandler.postDelayed(this, 500)
                if (activeBinder == null) {
                    snapshot = HostSnapshot()
                    return
                }
                if (!pollInFlight.compareAndSet(false, true)) {
                    return
                }
                val posted = runCatching {
                    worker.execute {
                        val next = runCatching { activeBinder.refresh() }.getOrNull()
                            ?: HostSnapshot()
                        mainHandler.post {
                            if (!disposed.get()) {
                                snapshot = next
                            }
                            pollInFlight.set(false)
                        }
                    }
                }.isSuccess
                if (!posted) {
                    pollInFlight.set(false)
                }
            }
        }
        mainHandler.post(poller)
        onDispose {
            disposed.set(true)
            mainHandler.removeCallbacks(poller)
        }
    }

    val notificationPermission = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) {}

    fun requestNotificationPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    // Service binder calls can touch disk and the native host; run them on the
    // worker thread and publish only the resulting snapshot on the main thread.
    fun runBinderAction(action: (HyperDriveService.LocalBinder) -> Unit) {
        val activeBinder = binder ?: return
        runCatching {
            worker.execute {
                runCatching { action(activeBinder) }
                val next = runCatching { activeBinder.refresh() }.getOrNull() ?: HostSnapshot()
                mainHandler.post { snapshot = next }
            }
        }
    }

    fun startLocalHost() {
        val blocks = capacityBlocks ?: return
        requestNotificationPermissionIfNeeded()
        val intent = Intent(context, HyperDriveService::class.java).apply {
            action = HyperDriveService.ACTION_START
            putExtra(HyperDriveService.EXTRA_CAPACITY_BLOCKS, blocks)
            putExtra(HyperDriveService.EXTRA_JOURNAL_BYTES, HyperDriveService.DEFAULT_JOURNAL_BYTES)
            putExtra(HyperDriveService.EXTRA_CHECKPOINT_BYTES, HyperDriveService.DEFAULT_CHECKPOINT_BYTES)
            putExtra(HyperDriveService.EXTRA_READ_ONLY, readOnly)
            putExtra(HyperDriveService.EXTRA_ALLOW_TRIM, allowTrim && !readOnly)
        }
        context.startForegroundService(intent)
    }

    if (showEraseDialog) {
        AlertDialog(
            onDismissRequest = { showEraseDialog = false },
            title = { Text("Erase local store?") },
            text = {
                Text(
                    "This permanently deletes ${snapshot.storeFile.ifEmpty { "hyperdrive.hdx" }} " +
                        "and all data in it, clears any wrapped volume key, and rotates the disk UUID. " +
                        "Start the host afterward to create a new encrypted store at the selected capacity.",
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showEraseDialog = false
                        runBinderAction { it.eraseStore() }
                    },
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = MaterialTheme.colorScheme.error,
                    ),
                ) {
                    Text("Erase store")
                }
            },
            dismissButton = {
                TextButton(onClick = { showEraseDialog = false }) {
                    Text("Cancel")
                }
            },
        )
    }

    if (showForgetDialog) {
        AlertDialog(
            onDismissRequest = { showForgetDialog = false },
            title = { Text("Forget paired computers?") },
            text = {
                Text(
                    "This removes all saved computer fingerprints. Active sessions close " +
                        "and each Windows computer must pair again with a new one-time code.",
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showForgetDialog = false
                        runBinderAction { it.forgetPairedClients() }
                    },
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = MaterialTheme.colorScheme.error,
                    ),
                ) {
                    Text("Forget all")
                }
            },
            dismissButton = {
                TextButton(onClick = { showForgetDialog = false }) {
                    Text("Cancel")
                }
            },
        )
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(
                Brush.verticalGradient(
                    listOf(
                        MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.30f),
                        MaterialTheme.colorScheme.background,
                        MaterialTheme.colorScheme.background,
                    ),
                ),
            ),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .safeDrawingPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Header(snapshot)

            StatusCard(snapshot)

            HostControlsCard(
                snapshot = snapshot,
                capacityBlocks = capacityBlocks,
                capacityError = capacityResult.error,
                onStart = { startLocalHost() },
                onStop = { runBinderAction { it.stopSharing() } },
            )

            PairingCard(
                snapshot = snapshot,
                advertisedHost = advertisedHost,
                onAdvertisedHostChange = { advertisedHost = it },
                localAddresses = localAddresses,
                onCreateOffer = {
                    runBinderAction { it.createPairingOffer(advertisedHost) }
                },
                onCancelOffer = {
                    runBinderAction { it.cancelPairingOffer() }
                },
                onCopyOffer = { code -> copyPairingCode(context, code) },
                onForgetClick = { showForgetDialog = true },
            )

            StorageSettingsCard(
                capacityText = capacityText,
                capacityUnit = capacityUnit,
                capacityResult = capacityResult,
                onCapacityTextChange = { raw ->
                    val filtered = raw.filter { it.isDigit() || it == '.' || it == ',' }
                    if (filtered.length <= 12 && filtered.count { it == '.' || it == ',' } <= 1) {
                        capacityText = filtered
                    }
                },
                onCapacityUnitChange = { capacityUnitName = it.name },
                onPresetSelected = { preset ->
                    capacityText = preset.value
                    capacityUnitName = preset.unit.name
                },
                readOnly = readOnly,
                onReadOnlyChange = { enabled ->
                    readOnly = enabled
                    if (enabled) {
                        allowTrim = false
                    }
                },
                allowTrim = allowTrim,
                onAllowTrimChange = { allowTrim = it },
                editingEnabled = !snapshot.active,
                storeFile = snapshot.storeFile.ifEmpty { "hyperdrive.hdx" },
                storeExists = snapshot.storeExists,
                canErase = !snapshot.active && binder != null,
                onEraseClick = { showEraseDialog = true },
            )

            GamingGuidanceCard()

            FooterNote()
        }
    }
}

@Composable
private fun Header(snapshot: HostSnapshot) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(54.dp)
                    .clip(RoundedCornerShape(18.dp))
                    .background(
                        Brush.linearGradient(
                            listOf(
                                MaterialTheme.colorScheme.primary,
                                MaterialTheme.colorScheme.tertiary,
                            ),
                        ),
                    ),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "HD",
                    color = MaterialTheme.colorScheme.onPrimary,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Black,
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "HyperDrive X",
                    style = MaterialTheme.typography.headlineSmall,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    text = "Phone storage host",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            StatusPill(
                active = snapshot.active,
                hasError = snapshot.lastError != null || snapshot.transportError != null,
            )
        }
        Text(
            text = "Host a journaled block store from this phone for your Windows PC over pinned TLS 1.3.",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(
            modifier = Modifier.horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            InfoChip("Sparse journaled store")
            InfoChip("Pinned TLS 1.3")
            InfoChip("One-time pairing")
        }
    }
}

@Composable
private fun InfoChip(label: String) {
    Surface(
        shape = RoundedCornerShape(50),
        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f),
    ) {
        Text(
            text = label,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onPrimaryContainer,
        )
    }
}

@Composable
private fun StatusPill(active: Boolean, hasError: Boolean) {
    val containerColor = when {
        hasError -> MaterialTheme.colorScheme.errorContainer
        active -> MaterialTheme.colorScheme.primaryContainer
        else -> MaterialTheme.colorScheme.surfaceVariant
    }
    val contentColor = when {
        hasError -> MaterialTheme.colorScheme.onErrorContainer
        active -> MaterialTheme.colorScheme.onPrimaryContainer
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val dotColor = when {
        hasError -> MaterialTheme.colorScheme.error
        active -> MaterialTheme.colorScheme.primary
        else -> MaterialTheme.colorScheme.outline
    }
    val label = when {
        hasError -> "Error"
        active -> "Running"
        else -> "Stopped"
    }
    Surface(
        shape = RoundedCornerShape(50),
        color = containerColor,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
            Spacer(modifier = Modifier.width(6.dp))
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.SemiBold,
                color = contentColor,
            )
        }
    }
}

@Composable
private fun AppCard(content: @Composable ColumnScope.() -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(24.dp),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)),
    ) {
        Column(
            modifier = Modifier.padding(18.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
            content = content,
        )
    }
}

@Composable
private fun SectionHeader(title: String, subtitle: String) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleLarge,
            fontWeight = FontWeight.SemiBold,
        )
        Text(
            text = subtitle,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun StatusCard(snapshot: HostSnapshot) {
    AppCard {
        SectionHeader(
            title = "Live storage status",
            subtitle = when {
                snapshot.lastError != null -> "The storage host reported an error."
                snapshot.active && snapshot.transportRunning ->
                    "Host is running and the TLS listener is accepting connections."
                snapshot.active -> "Host is running, but the TLS transport is not available."
                snapshot.storeExists -> "An existing local store is ready to open."
                else -> "No local host is running yet."
            },
        )

        snapshot.lastError?.let { ErrorPanel("Storage error", it) }
        snapshot.transportError?.let { ErrorPanel("Transport error", it) }

        if (snapshot.active) {
            ActiveStorageContent(snapshot)
        } else {
            InactiveStorageContent(snapshot)
        }
    }
}

@Composable
private fun HostControlsCard(
    snapshot: HostSnapshot,
    capacityBlocks: Long?,
    capacityError: String?,
    onStart: () -> Unit,
    onStop: () -> Unit,
) {
    AppCard {
        SectionHeader(
            title = "Host controls",
            subtitle = if (snapshot.active) {
                "Stop the host before changing policy or erasing the store. Stopping ends active sessions."
            } else {
                "Opening the host starts the local store and the pinned TLS 1.3 listener."
            },
        )
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Button(
                onClick = onStart,
                enabled = !snapshot.active && capacityBlocks != null,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(54.dp),
                shape = RoundedCornerShape(18.dp),
            ) {
                Text(
                    text = when {
                        snapshot.active -> "Local host is running"
                        snapshot.storeExists -> "Open existing local host"
                        else -> "Create and start local host"
                    },
                    fontWeight = FontWeight.SemiBold,
                )
            }
            if (!snapshot.active && capacityBlocks == null) {
                Text(
                    text = capacityError ?: "Enter a valid storage size to enable the host.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            OutlinedButton(
                onClick = onStop,
                enabled = snapshot.active ||
                    snapshot.lastError != null ||
                    snapshot.transportError != null,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(50.dp),
                shape = RoundedCornerShape(16.dp),
                colors = ButtonDefaults.outlinedButtonColors(
                    contentColor = MaterialTheme.colorScheme.error,
                ),
            ) {
                Text("Stop local host")
            }
        }
    }
}

@Composable
private fun PairingCard(
    snapshot: HostSnapshot,
    advertisedHost: String,
    onAdvertisedHostChange: (String) -> Unit,
    localAddresses: List<String>,
    onCreateOffer: () -> Unit,
    onCancelOffer: () -> Unit,
    onCopyOffer: (String) -> Unit,
    onForgetClick: () -> Unit,
) {
    val offer = snapshot.pairingOffer
    val transportReady = snapshot.active && snapshot.transportRunning
    AppCard {
        SectionHeader(
            title = "Secure pairing",
            subtitle = "Pinned TLS 1.3 listener with the proposed HDP AUTH handshake. Pair each Windows computer with a one-time code.",
        )

        snapshot.transportError?.let { ErrorPanel("Transport error", it) }

        if (transportReady) {
            ListenerPanel(snapshot)

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))

            if (offer == null) {
                OutlinedTextField(
                    value = advertisedHost,
                    onValueChange = { raw ->
                        onAdvertisedHostChange(raw.filter { !it.isWhitespace() }.take(80))
                    },
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("Advertised phone address") },
                    supportingText = {
                        Text("The IP address or hostname the Windows computer can reach.")
                    },
                    singleLine = true,
                    shape = RoundedCornerShape(14.dp),
                )
                if (localAddresses.isNotEmpty()) {
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        localAddresses.forEach { address ->
                            FilterChip(
                                selected = advertisedHost == address,
                                onClick = { onAdvertisedHostChange(address) },
                                label = { Text(address) },
                            )
                        }
                    }
                } else {
                    Text(
                        text = "No Wi-Fi IPv4 address detected. Enter a reachable address or use ADB port forwarding.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Button(
                    onClick = onCreateOffer,
                    enabled = advertisedHost.isNotBlank(),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(50.dp),
                    shape = RoundedCornerShape(16.dp),
                ) {
                    Text("Create pairing code", fontWeight = FontWeight.SemiBold)
                }
                Text(
                    text = "A pairing code is valid for up to 2 minutes and can be used once. Expiry is enforced on this phone.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                PairingOfferPanel(offer, onCopyOffer, onCancelOffer)
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))

            PairedComputersPanel(snapshot, onForgetClick)
        } else {
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = if (snapshot.active) {
                        "The TLS transport is not running, so pairing and remote connections are unavailable."
                    } else {
                        "Start the local host to open the TLS listener and create a pairing code."
                    },
                    modifier = Modifier.padding(14.dp),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ListenerPanel(snapshot: HostSnapshot) {
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.45f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.primary),
                )
                Text(
                    text = "Listening on port ${snapshot.transportPort} · " +
                        if (snapshot.transportAuthRequired) "AUTH required" else "AUTH disabled",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Text(
                text = "Paired computers: ${snapshot.pairedClients} · " +
                    "Active sessions: ${snapshot.activeSessions}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = "Connections ${snapshot.totalConnections} · " +
                    "Sessions ${snapshot.totalSessions} · " +
                    "Pairings ${snapshot.totalPairings} · " +
                    "Failed ${snapshot.failedConnections}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun PairingOfferPanel(
    offer: PairingOfferState,
    onCopyOffer: (String) -> Unit,
    onCancelOffer: () -> Unit,
) {
    val expiryFormat = remember { SimpleDateFormat("HH:mm:ss", Locale.getDefault()) }
    val expiresAtLocal = remember(offer.expiresAtMs) {
        expiryFormat.format(Date(offer.expiresAtMs))
    }
    Surface(
        shape = RoundedCornerShape(18.dp),
        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.45f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "One-time pairing code",
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "Paste this code on the Windows client. It expires at $expiresAtLocal " +
                    "(phone local time) and can be used once.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SelectionContainer {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.surface,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = offer.code,
                        modifier = Modifier.padding(12.dp),
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Button(
                    onClick = { onCopyOffer(offer.code) },
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(14.dp),
                ) {
                    Text("Copy code")
                }
                OutlinedButton(
                    onClick = onCancelOffer,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(14.dp),
                ) {
                    Text("Cancel")
                }
            }
        }
    }
}

@Composable
private fun PairedComputersPanel(snapshot: HostSnapshot, onForgetClick: () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = "Paired computers (${snapshot.pairedClients})",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
        )
        if (snapshot.pairedFingerprints.isEmpty()) {
            Text(
                text = "No computers paired yet.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                snapshot.pairedFingerprints.forEach { fingerprint ->
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        SelectionContainer {
                            Text(
                                text = fingerprint,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                            )
                        }
                    }
                }
            }
        }
        if (snapshot.pairedClients > 0) {
            OutlinedButton(
                onClick = onForgetClick,
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(14.dp),
                colors = ButtonDefaults.outlinedButtonColors(
                    contentColor = MaterialTheme.colorScheme.error,
                ),
            ) {
                Text("Forget paired computers...")
            }
        }
    }
}

@Composable
private fun ActiveStorageContent(snapshot: HostSnapshot) {
    val capacityBlocks = snapshot.capacityBlocks.coerceAtLeast(1L)
    val ratio = (snapshot.allocatedBlocks.toFloat() / capacityBlocks.toFloat()).coerceIn(0f, 1f)
    val percent = (ratio * 100f).roundToInt()

    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Space allocated",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "$percent%",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(10.dp)
                    .clip(RoundedCornerShape(50))
                    .background(MaterialTheme.colorScheme.surfaceVariant),
            ) {
                if (ratio > 0f) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth(ratio)
                            .fillMaxHeight()
                            .clip(RoundedCornerShape(50))
                            .background(
                                Brush.horizontalGradient(
                                    listOf(
                                        MaterialTheme.colorScheme.primary,
                                        MaterialTheme.colorScheme.tertiary,
                                    ),
                                ),
                            ),
                    )
                }
            }
        }

        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            MetricTile(
                label = "Capacity",
                value = formatBytes(snapshot.capacityBlocks * 4096),
                detail = "${formatBlockCount(snapshot.capacityBlocks)} blocks",
                modifier = Modifier.weight(1f),
            )
            MetricTile(
                label = "Allocated",
                value = formatBytes(snapshot.allocatedBlocks * 4096),
                detail = "${formatBlockCount(snapshot.allocatedBlocks)} blocks",
                modifier = Modifier.weight(1f),
            )
        }

        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            MetricTile(
                label = "Committed",
                value = snapshot.committedSequence.toString(),
                detail = "session sequence",
                modifier = Modifier.weight(1f),
            )
            MetricTile(
                label = "Pending",
                value = snapshot.pendingRequests.toString(),
                detail = "requests in flight",
                modifier = Modifier.weight(1f),
            )
        }

        if (snapshot.readOnly) {
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.tertiaryContainer.copy(alpha = 0.65f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = "Read-only mode is active: write and TRIM requests from connected computers are rejected.",
                    modifier = Modifier.padding(12.dp),
                    style = MaterialTheme.typography.bodySmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onTertiaryContainer,
                )
            }
        }

        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))

        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            StatRow("HDP state", snapshot.state.ifEmpty { "unknown" })
            StatRow("Store file", snapshot.storeFile.ifEmpty { "hyperdrive.hdx" })
            StatRow(
                "Store format",
                when {
                    snapshot.encrypted -> "v${snapshot.storeFormatVersion} (AES-256-GCM encrypted)"
                    snapshot.storeFormatVersion > 0L ->
                        "v${snapshot.storeFormatVersion} (legacy plaintext)"
                    else -> "unknown"
                },
            )
            StatRow(
                "Key epoch",
                if (snapshot.encrypted) snapshot.keyEpoch.toString() else "none (plaintext)",
            )
            StatRow("Journal used", formatBytes(snapshot.journalBytesUsed))
            StatRow("Store generation", snapshot.storeGeneration.toString())
            StatRow("Recovery", recoveryLabel(snapshot))
            StatRow(
                "Policy",
                "${if (snapshot.readOnly) "Read-only" else "Read/write"} · " +
                    (if (snapshot.readOnly) {
                        "TRIM disabled"
                    } else if (snapshot.allowTrim) {
                        "TRIM allowed"
                    } else {
                        "TRIM disabled"
                    }),
            )
        }
    }
}

@Composable
private fun InactiveStorageContent(snapshot: HostSnapshot) {
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = if (snapshot.storeExists) "Existing local store found" else "No local store yet",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = if (snapshot.storeExists) {
                    "${snapshot.storeFile.ifEmpty { "hyperdrive.hdx" }} opens at its saved capacity and " +
                        "existing format: encrypted v2 when its wrapped key is present, otherwise legacy " +
                        "plaintext v1. There is no automatic v1-to-v2 migration; erase it below to create " +
                        "an encrypted store at a different size."
                } else {
                    "Choose any capacity below and start the local host to create " +
                        "${snapshot.storeFile.ifEmpty { "hyperdrive.hdx" }} as an encrypted format-v2 " +
                        "store with an Android Keystore-wrapped volume key."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun StorageSettingsCard(
    capacityText: String,
    capacityUnit: CapacityUnit,
    capacityResult: CapacityResult,
    onCapacityTextChange: (String) -> Unit,
    onCapacityUnitChange: (CapacityUnit) -> Unit,
    onPresetSelected: (CapacityPreset) -> Unit,
    readOnly: Boolean,
    onReadOnlyChange: (Boolean) -> Unit,
    allowTrim: Boolean,
    onAllowTrimChange: (Boolean) -> Unit,
    editingEnabled: Boolean,
    storeFile: String,
    storeExists: Boolean,
    canErase: Boolean,
    onEraseClick: () -> Unit,
) {
    val effectiveAllowTrim = allowTrim && !readOnly
    AppCard {
        SectionHeader(
            title = "Storage & policy",
            subtitle = "Size is applied when a new store is created. Existing stores keep their saved geometry.",
        )

        if (!editingEnabled) {
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.6f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = "The local host is running. Stop it to change capacity or policy settings.",
                    modifier = Modifier.padding(12.dp),
                    style = MaterialTheme.typography.bodySmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                )
            }
        }

        Row(
            modifier = Modifier.horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            CAPACITY_PRESETS.forEach { preset ->
                FilterChip(
                    selected = capacityResult.blocks == preset.blocks,
                    onClick = { onPresetSelected(preset) },
                    enabled = editingEnabled,
                    label = { Text(preset.label) },
                )
            }
        }

        OutlinedTextField(
            value = capacityText,
            onValueChange = onCapacityTextChange,
            modifier = Modifier.fillMaxWidth(),
            label = { Text("Custom size") },
            suffix = { Text(capacityUnit.label) },
            singleLine = true,
            enabled = editingEnabled,
            isError = capacityResult.error != null,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
            shape = RoundedCornerShape(14.dp),
        )

        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Unit",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            CapacityUnit.entries.forEach { unit ->
                FilterChip(
                    selected = capacityUnit == unit,
                    onClick = { onCapacityUnitChange(unit) },
                    enabled = editingEnabled,
                    label = { Text(unit.label) },
                )
            }
        }

        val blocks = capacityResult.blocks
        Text(
            text = capacityResult.error ?: buildString {
                append("= ")
                append(formatBytes(blocks!! * Capacity.BLOCK_SIZE_BYTES))
                append(" · ")
                append(formatBlockCount(blocks))
                append(" blocks")
            },
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (capacityResult.error == null) FontWeight.SemiBold else FontWeight.Normal,
            color = if (capacityResult.error != null) {
                MaterialTheme.colorScheme.error
            } else {
                MaterialTheme.colorScheme.primary
            },
        )
        Text(
            text = "1 GB = 1,024 MB. Space is logical and sparse, so the file grows as data is written.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        if (storeExists) {
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.55f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "Existing store: $storeFile",
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        text = "To use a different capacity, stop the host and erase this store first. " +
                            "Erasing deletes its data, clears any wrapped volume key, and rotates the disk UUID. " +
                            "Legacy plaintext v1 stores are not migrated in place.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    OutlinedButton(
                        onClick = onEraseClick,
                        enabled = canErase,
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(14.dp),
                        colors = ButtonDefaults.outlinedButtonColors(
                            contentColor = MaterialTheme.colorScheme.error,
                        ),
                    ) {
                        Text("Erase local store...")
                    }
                }
            }
        }

        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))

        ToggleRow(
            title = "Read-only mode",
            description = "Advertise the store as read-only and reject writes. Turns TRIM off.",
            checked = readOnly,
            enabled = editingEnabled,
            onCheckedChange = onReadOnlyChange,
        )
        ToggleRow(
            title = "Allow TRIM",
            description = if (readOnly) {
                "Unavailable in read-only mode; TRIM is forced off."
            } else {
                "Allow paired Windows clients to discard blocks through HDP UNMAP."
            },
            checked = effectiveAllowTrim,
            enabled = editingEnabled && !readOnly,
            onCheckedChange = onAllowTrimChange,
        )
    }
}

@Composable
private fun GamingGuidanceCard() {
    AppCard {
        SectionHeader(
            title = "Gaming & performance — honest notes",
            subtitle = "What this phone-side host does today, how to give the link its best chance, and what remains unverified or out of scope.",
        )
        GuidanceRow(
            marker = "NOW",
            color = MaterialTheme.colorScheme.primary,
            title = "What works here",
            body = "Sparse journaled block store from 1 MB to 16 TB, encrypted format-v2 stores with an Android Keystore-wrapped volume key for new stores, pinned TLS 1.3 transport, and one-time pairing. Read-only and TRIM policies are enforced by the host.",
        )
        GuidanceRow(
            marker = "TIP",
            color = MaterialTheme.colorScheme.tertiary,
            title = "Give the link its best chance",
            body = "Prefer 5 GHz Wi-Fi or USB tethering, keep the phone charging, leave the foreground notification running, and stay close to the access point. Battery savers and thermal throttling can stall remote I/O.",
        )
        GuidanceRow(
            marker = "PC",
            color = MaterialTheme.colorScheme.secondary,
            title = "Playing games from the phone (Windows side)",
            body = "The Windows service, desktop console, and HyperDriveVmd driver source are in this repository. After a real WDK build and test-signing in a disposable VM, install the driver, initialize the virtual disk, create an NTFS volume, and add a Steam, Epic, or Xbox library folder on that drive. Windows sends the game writes through to this phone.",
        )
        GuidanceRow(
            marker = "NOTE",
            color = MaterialTheme.colorScheme.error,
            title = "What is not promised",
            body = "New Android stores use AES-256-GCM format v2 with a volume key wrapped by Android Keystore, which may be software-backed on some devices; existing legacy plaintext-v1 stores still open unencrypted and are not migrated automatically. Rollback anchors, rekey UI, and device power-cut/Keystore verification are not wired into this app yet. A remote virtual disk is slower than local NVMe, kernel anti-cheat or DRM may reject virtual or remote disks, and no FPS, ping, or anti-cheat bypass is claimed. Windows Gaming Mode (low-latency bridge polling; one busy core while idle) is toggled in the desktop app, not here.",
        )
    }
}

@Composable
private fun GuidanceRow(
    marker: String,
    color: Color,
    title: String,
    body: String,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = color.copy(alpha = 0.16f),
        ) {
            Text(
                text = marker,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.Bold,
                color = color,
            )
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = body,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun FooterNote() {
    Surface(
        shape = RoundedCornerShape(18.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = "About this build",
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "HyperDrive Mobile v0.1.0 hosts a local journaled block store over pinned TLS 1.3 " +
                    "with a proposed HDP AUTH profile that still awaits independent security review. " +
                    "New stores use encrypted format v2 (AES-256-GCM) with an Android Keystore-wrapped " +
                    "volume key; legacy plaintext format-v1 stores still open without automatic migration, " +
                    "and rollback anchors and rekey UI are not wired into the app. The " +
                    "Windows service, desktop console, and HyperDriveVmd 0.3.0 driver source are " +
                    "included, but a real WDK build, signing, driver install, VM test, and end-to-end " +
                    "Windows mount are not yet verified.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun ErrorPanel(label: String, message: String) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.errorContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            Text(
                text = message,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
        }
    }
}

@Composable
private fun MetricTile(
    label: String,
    value: String,
    detail: String,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .clip(RoundedCornerShape(16.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f))
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = detail,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun ToggleRow(
    title: String,
    description: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(
                text = description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            enabled = enabled,
        )
    }
}

@Composable
private fun StatRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(0.42f),
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodyMedium,
            fontFamily = FontFamily.Monospace,
            textAlign = TextAlign.End,
            modifier = Modifier.weight(0.58f),
        )
    }
}

private fun recoveryLabel(snapshot: HostSnapshot): String {
    val replayed = if (snapshot.recoveryTransactions == 0L) {
        "Clean"
    } else {
        "${snapshot.recoveryTransactions} replayed"
    }
    return if (snapshot.recoveryTailDiscarded) "$replayed · tail discarded" else replayed
}

private fun formatBlockCount(blocks: Long): String =
    String.format(Locale.US, "%,d", blocks)

private fun formatBytes(bytes: Long): String {
    val kib = 1024.0
    val mib = kib * 1024.0
    val gib = mib * 1024.0
    val tib = gib * 1024.0
    return when {
        bytes >= tib -> String.format(Locale.US, "%.2f TB", bytes / tib)
        bytes >= gib -> String.format(Locale.US, "%.2f GB", bytes / gib)
        bytes >= mib -> String.format(Locale.US, "%.1f MB", bytes / mib)
        bytes >= kib -> String.format(Locale.US, "%.1f KB", bytes / kib)
        else -> "$bytes B"
    }
}
