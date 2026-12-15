package se.sensnology.rave

import android.Manifest
import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.net.Network
import android.net.Uri
import android.net.http.SslError
import android.os.Build
import android.provider.Settings
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.os.SystemClock
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.webkit.CookieManager
import android.webkit.MimeTypeMap
import android.webkit.RenderProcessGoneDetail
import android.webkit.SslErrorHandler
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.PopupMenu
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.content.IntentCompat
import androidx.core.text.HtmlCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import se.sensnology.rave.core.Attachment
import se.sensnology.rave.core.AttachmentGuard
import se.sensnology.rave.core.BridgeLogin
import se.sensnology.rave.core.BridgeProtocol
import se.sensnology.rave.core.Capture
import se.sensnology.rave.core.ComposeMerge
import se.sensnology.rave.core.ComposeRequest
import se.sensnology.rave.core.Health
import se.sensnology.rave.core.IntentParts
import se.sensnology.rave.core.LoadError
import se.sensnology.rave.core.NavAction
import se.sensnology.rave.core.NavigationGuard
import se.sensnology.rave.core.OAuthBounce
import se.sensnology.rave.core.PendingSignIn
import se.sensnology.rave.core.PushPolicy
import se.sensnology.rave.core.SignOut
import se.sensnology.rave.core.Origin
import se.sensnology.rave.core.OutboundQueue
import se.sensnology.rave.core.PageMessage
import se.sensnology.rave.core.PdfPreview
import se.sensnology.rave.core.Reconnect
import se.sensnology.rave.core.RecentOpens
import se.sensnology.rave.core.ResumeSignal
import se.sensnology.rave.core.ServerAddress
import se.sensnology.rave.core.UnreadBadge
import se.sensnology.rave.pdf.PdfFiles
import se.sensnology.rave.pdf.PdfViewerActivity
import se.sensnology.rave.push.AppState
import se.sensnology.rave.push.Notifier
import se.sensnology.rave.push.PushEvents
import se.sensnology.rave.push.PushKeys
import se.sensnology.rave.push.PushRegistrar
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import javax.net.ssl.SSLException

/**
 * The whole app: a setup screen, then the user's Rave server in a WebView, plus what only an app
 * can do (mailto/share intents, native push, downloads, OAuth bounce).
 */
class MainActivity : ComponentActivity() {
    private lateinit var prefs: Prefs
    private lateinit var downloads: Downloads
    private val io: ExecutorService = Executors.newCachedThreadPool()
    private val main = Handler(Looper.getMainLooper())
    private val outbound = OutboundQueue()
    private val resumeSignal = ResumeSignal()
    private val printer = EmailPrinter(this)

    @Volatile private var origin: Origin? = null
    @Volatile private var webUserAgent: String? = null
    private val pdfOpens = RecentOpens()
    private var webView: WebView? = null
    private var loaded = false
    private var pageCanGoBack = false
    private var awaitingBackResult = false
    private var lastInsidePath: String? = null
    private var mainFrameTarget: String? = null
    private var fileCallback: ValueCallback<Array<Uri>>? = null
    /** The files (and their content URIs) a camera may write to for the open file chooser. */
    private val captureTargets = ArrayList<Pair<File, Uri>>()
    private var permissionResult: ((Boolean) -> Unit)? = null
    private var pushInFlight = false
    private var lastAttemptNewToken = false
    private val pendingBeforeSetup = ArrayList<Intent>()

    // Getting back after a failed load (network switch): see Reconnect and android/README.md.
    private val reconnect = Reconnect()
    private lateinit var networkWatcher: NetworkWatcher
    /** The current main-frame load failed (reset when a new one starts). */
    private var mainFrameFailed = false
    /** The error screen shows a load error (not TLS): automatic tries apply. */
    private var networkError = false
    private var lastErrorLabel: String? = null
    private var lastProbeError: String? = null
    private var probing = false
    private var foreground = false
    private val autoRetry = Runnable { attemptReconnect("timer") }
    private val silentRetry = Runnable { retryLoad("silent retry") }

    private lateinit var content: FrameLayout
    private lateinit var topBar: View
    private lateinit var topTitle: TextView
    private lateinit var setupView: View
    private lateinit var errorView: View
    private lateinit var errorDiag: TextView
    private lateinit var addressInput: EditText
    private lateinit var connectButton: Button
    private lateinit var continueButton: Button
    private lateinit var setupProgress: ProgressBar
    private lateinit var setupStatus: TextView

    private val backCallback = object : OnBackPressedCallback(false) {
        override fun handleOnBackPressed() = onBack()
    }
    private val backTimeout = Runnable {
        if (awaitingBackResult) {
            awaitingBackResult = false
            fallbackBack()
        }
    }

    private val fileChooser = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val cb = fileCallback
        fileCallback = null
        val captured = captureTargets.toList()
        captureTargets.clear()
        val ours = captured.map { it.second }.toSet()
        val data = result.data
        val picked: Array<Uri>? = if (result.resultCode != RESULT_OK || data == null) {
            null
        } else {
            val clip = data.clipData
            when {
                // Our own capture URI comes back in the clip data from some cameras: not a pick.
                clip != null && clip.itemCount > 0 && clip.getItemAt(0).uri !in ours ->
                    Array(clip.itemCount) { clip.getItemAt(it).uri }
                data.data != null && data.data !in ours -> arrayOf(data.data!!)
                else -> null
            }
        }
        // The camera wrote its picture or video to one of our files (and usually returns no data).
        val shot = if (result.resultCode == RESULT_OK) captured.firstOrNull { it.first.length() > 0 } else null
        val uris = picked ?: shot?.let { arrayOf(it.second) }
        captured.filter { it !== shot || picked != null }.forEach { it.first.delete() }
        cb?.onReceiveValue(uris)
    }

    /** The page's in-app chat sign-in running now (its request id), at most one. */
    private var bridgeLoginId: String? = null

    private val bridgeLoginLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val id = bridgeLoginId ?: return@registerForActivityResult
        bridgeLoginId = null
        val fields = if (result.resultCode == RESULT_OK) BridgeLoginActivity.fieldsFrom(result.data) else null
        val status = when {
            fields != null -> BridgeProtocol.LoginStatus.OK
            result.resultCode == BridgeLoginActivity.RESULT_ERROR -> BridgeProtocol.LoginStatus.ERROR
            else -> BridgeProtocol.LoginStatus.CANCELLED
        }
        outbound.send(BridgeProtocol.bridgeLoginResult(id, status, fields ?: emptyMap()))
    }

    private val permissionLauncher = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        val cb = permissionResult
        permissionResult = null
        cb?.invoke(granted)
    }

    // ---------------------------------------------------------------- lifecycle

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)
        prefs = Prefs(this)
        downloads = Downloads(this)
        bindViews()
        networkWatcher = NetworkWatcher(this, main) { info, reason -> onNetworkChanged(info != null, reason) }
        onBackPressedDispatcher.addCallback(this, backCallback)
        PushEvents.tokenChanged = { main.post { maybeReregisterPush() } }

        origin = prefs.origin
        if (origin == null) showSetup() else startWeb()
        checkWebViewVersion()
        if (savedInstanceState == null) handleIntent(intent)
        if (origin != null) ensureLoaded()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        foreground = true
        networkWatcher.start()
    }

    override fun onResume() {
        super.onResume()
        AppState.activityResumed = true
        // A notification opened leaves its group's summary behind.
        Notifier.tidySummaries(applicationContext)
        webView?.onResume()
        // A while in the background: the page reconnects its socket and refetches mail (it may
        // have missed events, and visibilitychange is not reliable in every WebView). A page still
        // loading fetches everything anyway, so nothing is queued for it.
        if (resumeSignal.onResume(SystemClock.elapsedRealtime()) && outbound.isReady) {
            outbound.send(BridgeProtocol.resume())
        }
        // Back from the background with the error showing: try again (the network may differ now).
        if (showingNetworkError()) scheduleReconnect("foreground", FOREGROUND_DELAY_MS)
    }

    override fun onPause() {
        AppState.activityResumed = false
        // What the mail notification counted was seen in the app: the next push counts afresh.
        prefs.mailSeenAt = System.currentTimeMillis()
        resumeSignal.onPause(SystemClock.elapsedRealtime())
        webView?.onPause()
        CookieManager.getInstance().flush()
        super.onPause()
    }

    override fun onStop() {
        foreground = false
        networkWatcher.stop()
        main.removeCallbacks(autoRetry)
        super.onStop()
    }

    override fun onDestroy() {
        PushEvents.tokenChanged = null
        main.removeCallbacks(autoRetry)
        main.removeCallbacks(silentRetry)
        fileCallback?.onReceiveValue(null)
        fileCallback = null
        printer.releaseAll()
        webView?.let {
            content.removeView(it)
            it.destroy()
        }
        webView = null
        super.onDestroy()
    }

    private fun bindViews() {
        val root = findViewById<View>(R.id.root)
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or
                    WindowInsetsCompat.Type.ime(),
            )
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
        content = findViewById(R.id.content)
        topBar = findViewById(R.id.top_bar)
        topTitle = findViewById(R.id.top_title)
        setupView = findViewById(R.id.setup)
        errorView = findViewById(R.id.error)
        errorDiag = findViewById(R.id.error_diag)
        addressInput = findViewById(R.id.address)
        connectButton = findViewById(R.id.connect)
        continueButton = findViewById(R.id.continue_anyway)
        setupProgress = findViewById(R.id.setup_progress)
        setupStatus = findViewById(R.id.setup_status)

        connectButton.setOnClickListener { onConnect() }
        addressInput.setOnEditorActionListener { _, actionId, event ->
            val enter = event?.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN
            if (actionId == EditorInfo.IME_ACTION_GO || enter) {
                onConnect()
                true
            } else {
                false
            }
        }
        findViewById<ImageButton>(R.id.top_close).setOnClickListener { origin?.let { loadMain(it.url(START_PATH)) } }
        findViewById<ImageButton>(R.id.top_menu).setOnClickListener { showMenu(it) }
        findViewById<Button>(R.id.error_retry).setOnClickListener { onRetryPressed() }
        findViewById<Button>(R.id.error_change_server).setOnClickListener { confirmChangeServer() }
    }

    // ---------------------------------------------------------------- setup

    private fun showSetup() {
        setupView.visibility = View.VISIBLE
        errorView.visibility = View.GONE
        topBar.visibility = View.GONE
        webView?.visibility = View.GONE
        setupProgress.visibility = View.GONE
        continueButton.visibility = View.GONE
        connectButton.isEnabled = true
        updateBack()
    }

    private fun onConnect() {
        continueButton.visibility = View.GONE
        val parsed = ServerAddress.parse(addressInput.text.toString())
        val o = when (parsed) {
            is ServerAddress.Result.Ok -> parsed.origin
            ServerAddress.Result.Empty -> return setupMessage(getString(R.string.setup_empty))
            ServerAddress.Result.NotHttps -> return setupMessage(getString(R.string.setup_not_https))
            ServerAddress.Result.Invalid -> return setupMessage(getString(R.string.setup_invalid))
        }
        connectButton.isEnabled = false
        setupProgress.visibility = View.VISIBLE
        setupMessage(getString(R.string.setup_checking, o.toString()))
        io.execute {
            val outcome: () -> Unit = try {
                when (val health = fetchHealth(o)) {
                    is Health.Rave -> {
                        { finishSetup(o, health.pushRelay) }
                    }
                    is Health.NotRave -> {
                        {
                            setupMessage(
                                getString(
                                    R.string.setup_not_rave,
                                    o.toString(),
                                    health.httpCode,
                                    health.contentType?.substringBefore(';')?.trim() ?: "?",
                                    health.finalUrl ?: o.toString(),
                                ),
                            )
                            continueButton.visibility = View.VISIBLE
                            continueButton.setOnClickListener { finishSetup(o, null) }
                        }
                    }
                }
            } catch (e: SSLException) {
                { setupMessage(getString(R.string.setup_tls, e.message ?: e.javaClass.simpleName)) }
            } catch (e: IOException) {
                { setupMessage(getString(R.string.setup_network, o.toString(), e.message ?: e.javaClass.simpleName)) }
            }
            main.post {
                if (isDestroyed) return@post
                connectButton.isEnabled = true
                setupProgress.visibility = View.GONE
                outcome()
            }
        }
    }

    private fun setupMessage(text: String) {
        setupStatus.text = text
        setupStatus.visibility = View.VISIBLE
    }

    private fun finishSetup(o: Origin, relay: String?) {
        prefs.origin = o
        prefs.relayUrl = relay
        origin = o
        setupView.visibility = View.GONE
        startWeb()
        val pending = pendingBeforeSetup.toList()
        pendingBeforeSetup.clear()
        pending.forEach { handleIntent(it) }
        ensureLoaded()
    }

    /**
     * `GET <origin>/api/health`, with the WebView's cookies (an auth proxy may need them). With
     * [network], bound to that network (its DNS too): the reachability probe after a failed load.
     */
    private fun fetchHealth(o: Origin, network: Network? = null, timeoutMs: Int = 15_000): Health {
        val url = o.url("/api/health")
        val conn = (network?.openConnection(URL(url)) ?: URL(url).openConnection()) as HttpURLConnection
        try {
            conn.connectTimeout = timeoutMs
            conn.readTimeout = timeoutMs
            conn.instanceFollowRedirects = true
            conn.setRequestProperty("Accept", "application/json")
            CookieManager.getInstance().getCookie(url)?.let { conn.setRequestProperty("Cookie", it) }
            val code = conn.responseCode
            val stream = if (code < 400) conn.inputStream else conn.errorStream
            val body = stream?.use { readLimited(it, 64 * 1024)?.toString(Charsets.UTF_8) ?: "" } ?: ""
            return Health.parse(code, conn.contentType, body, conn.url?.toString())
        } finally {
            conn.disconnect()
        }
    }

    private fun refreshRelay() {
        val o = origin ?: return
        io.execute {
            try {
                val h = fetchHealth(o)
                if (h is Health.Rave) main.post { if (origin == o) prefs.relayUrl = h.pushRelay }
            } catch (_: IOException) {
                // Offline or behind a proxy: keep the last known relay.
            }
        }
    }

    // ---------------------------------------------------------------- WebView

    @SuppressLint("SetJavaScriptEnabled")
    private fun startWeb() {
        val o = origin ?: return
        setupView.visibility = View.GONE
        webView?.let {
            it.visibility = View.VISIBLE
            return
        }
        WebView.setWebContentsDebuggingEnabled(BuildConfig.DEBUG)
        val wv = WebView(this)
        wv.layoutParams = FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT)
        with(wv.settings) {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            setSupportMultipleWindows(true)
            javaScriptCanOpenWindowsAutomatically = false
            mediaPlaybackRequiresUserGesture = true
            setGeolocationEnabled(false)
            userAgentString = "$userAgentString RaveMail/${BuildConfig.VERSION_NAME}"
        }
        webUserAgent = wv.settings.userAgentString
        // Passkeys as this app: Android answers only for a server whose domain lists the app in
        // /.well-known/assetlinks.json (Rave serves it), and the server sees the app's
        // android:apk-key-hash origin. The WebView may still turn it off: logged for adb logcat.
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_AUTHENTICATION)) {
            WebSettingsCompat.setWebAuthenticationSupport(wv.settings, WebSettingsCompat.WEB_AUTHENTICATION_SUPPORT_FOR_APP)
            Log.i(TAG, "WebAuthn support: ${WebSettingsCompat.getWebAuthenticationSupport(wv.settings)}")
        } else {
            Log.w(TAG, "WebView without WEB_AUTHENTICATION: no passkeys in the app")
        }
        CookieManager.getInstance().setAcceptCookie(true)
        CookieManager.getInstance().setAcceptThirdPartyCookies(wv, false)

        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            WebViewCompat.addWebMessageListener(wv, BridgeProtocol.OBJECT_NAME, setOf(o.toString())) { _, message, sourceOrigin, isMainFrame, reply ->
                if (!isMainFrame || Origin.of(sourceOrigin.toString()) != origin) return@addWebMessageListener
                val msg = BridgeProtocol.parse(message.data) ?: return@addWebMessageListener
                onPageMessage(msg) { text -> reply.postMessage(text) }
            }
        } else {
            Log.w(TAG, "WebView without WEB_MESSAGE_LISTENER: no bridge (compose, push, back)")
        }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            WebViewCompat.addDocumentStartJavaScript(wv, Downloads.DOCUMENT_START_SCRIPT, setOf(o.toString()))
        }
        wv.webViewClient = Client()
        wv.webChromeClient = Chrome()
        wv.setDownloadListener { url, userAgent, contentDisposition, mimeType, _ ->
            onDownload(url, userAgent, contentDisposition, mimeType)
        }
        content.addView(wv, 0)
        webView = wv
        // A chat sign-in cut short (process killed) may have left the network's session behind.
        BridgeLoginActivity.deleteProfile()
        refreshRelay()
    }

    /** Loads the start page (or [hash] on it) unless something was loaded already. */
    private fun ensureLoaded(hash: String? = null) {
        val o = origin ?: return
        if (loaded) return
        loadMain(o.url(START_PATH) + (hash ?: ""))
    }

    /** Loads [url] in the WebView; with [keepError] the error screen stays until the page has loaded. */
    private fun loadMain(url: String, keepError: Boolean = false) {
        val wv = webView ?: return
        loaded = true
        mainFrameFailed = false
        if (!keepError) {
            errorView.visibility = View.GONE
            networkError = false
        }
        mainFrameTarget = url
        if (Origin.of(url) == origin) lastInsidePath = Uri.parse(url).path
        wv.loadUrl(url)
    }

    private fun hasRaveSession(): Boolean {
        val o = origin ?: return false
        val cookies = CookieManager.getInstance().getCookie(o.url("/")) ?: return false
        return cookies.split(';').any { it.trim().startsWith("rav_session_") }
    }

    private inner class Client : WebViewClient() {
        /**
         * Watches the page signing out (push off for this device), and takes attachment preview
         * frames that turn out to be PDFs (see [interceptPdfPreview]). Runs off the main thread.
         */
        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
            val o = origin ?: return null
            val url = request.url.toString()
            if (SignOut.isSignOut(request.method, url, o)) main.post { onSignedOut() }
            if (PdfPreview.isCandidate(request.method, url, o, request.isForMainFrame, request.requestHeaders)) {
                return interceptPdfPreview(url, request.requestHeaders)
            }
            return null
        }

        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val o = origin ?: return true
            val url = request.url.toString()
            val showingForeign = view.url?.let { Origin.of(it) != o } ?: false
            val allowForeign = NavigationGuard.foreignAllowed(hasRaveSession(), showingForeign, request.isRedirect, lastInsidePath)
            val action = NavigationGuard.decide(url, o, request.isForMainFrame, allowForeign)
            if (action == NavAction.INSIDE) {
                if (request.isForMainFrame) {
                    mainFrameFailed = false
                    mainFrameTarget = url
                    if (Origin.of(url) == o) lastInsidePath = request.url.path
                }
                return false
            }
            handleOutside(action, url)
            return true
        }

        override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
            outbound.onPageGone()
            pageCanGoBack = false
            awaitingBackResult = false
            if (url != null) mainFrameTarget = url
            updateTopBar(url)
            updateBack()
        }

        override fun onPageFinished(view: WebView, url: String?) {
            if (view === webView && !mainFrameFailed && url != null && !url.startsWith("about:")) onPageLoaded(view)
            updateTopBar(url)
            updateBack()
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
            updateBack()
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (!request.isForMainFrame || view !== webView) return
            if (error.errorCode == ERROR_UNSUPPORTED_SCHEME) return
            onMainFrameError(error.errorCode, error.description, request.url)
        }

        /** Never proceeds: the connection stops and the reason is shown. */
        @SuppressLint("WebViewClientOnReceivedSslError")
        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) {
            handler.cancel()
            val target = Origin.of(mainFrameTarget ?: view.url)
            if (target != null && Origin.of(error.url) == target) {
                Log.i(TAG, "TLS error on ${target.host}: ${error.primaryError}")
                main.removeCallbacks(silentRetry)
                main.removeCallbacks(autoRetry)
                networkError = false
                showError(getString(R.string.error_tls_title), getString(R.string.ssl_detail, sslReason(error), target.host), null)
            }
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            Log.w(TAG, "WebView renderer gone (crash=${detail.didCrash()}); recreating")
            if (view === webView) recreateWebView { ensureLoaded() }
            return true
        }
    }

    private inner class Chrome : WebChromeClient() {
        override fun onShowFileChooser(
            view: WebView,
            callback: ValueCallback<Array<Uri>>,
            params: FileChooserParams,
        ): Boolean {
            fileCallback?.onReceiveValue(null)
            fileCallback = callback
            captureTargets.forEach { it.first.delete() }
            captureTargets.clear()
            val pick = params.createIntent()
            if (params.mode == FileChooserParams.MODE_OPEN_MULTIPLE) pick.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            // The camera next to the picker for pictures and videos; `capture` opens it at once.
            val kinds = Capture.kinds(params.acceptTypes)
            val direct = Capture.direct(params.isCaptureEnabled, kinds)
            val intent = when {
                direct != null -> captureIntent(direct) ?: pick
                kinds.isEmpty() -> pick
                else -> {
                    val cameras = kinds.mapNotNull { captureIntent(it) }
                    Intent.createChooser(pick, null).apply {
                        if (cameras.isNotEmpty()) putExtra(Intent.EXTRA_INITIAL_INTENTS, cameras.toTypedArray())
                    }
                }
            }
            try {
                fileChooser.launch(intent)
            } catch (_: ActivityNotFoundException) {
                if (intent !== pick) {
                    // No camera app: the picker alone.
                    captureTargets.forEach { it.first.delete() }
                    captureTargets.clear()
                    try {
                        fileChooser.launch(pick)
                        return true
                    } catch (_: ActivityNotFoundException) {
                    }
                }
                fileCallback = null
                callback.onReceiveValue(null)
                toast(R.string.file_chooser_none)
            }
            return true
        }

        /** Every new window (links from the mail iframe, target=_blank) leaves the app. */
        override fun onCreateWindow(view: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: Message): Boolean {
            if (!isUserGesture) return false
            val temp = WebView(this@MainActivity)
            temp.settings.javaScriptEnabled = false
            var handled = false
            fun take(url: String?) {
                if (handled || url.isNullOrEmpty() || url == "about:blank") return
                handled = true
                openFromNewWindow(url)
                main.post { temp.destroy() }
            }
            temp.webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(v: WebView, request: WebResourceRequest): Boolean {
                    take(request.url.toString())
                    return true
                }

                override fun onPageStarted(v: WebView, url: String?, favicon: Bitmap?) {
                    if (url != null && url != "about:blank") {
                        v.stopLoading()
                        take(url)
                    }
                }
            }
            (resultMsg.obj as WebView.WebViewTransport).webView = temp
            resultMsg.sendToTarget()
            main.postDelayed({ if (!handled) temp.destroy() }, 60_000)
            return true
        }

        override fun onPermissionRequest(request: android.webkit.PermissionRequest) {
            request.deny()
        }

        override fun onGeolocationPermissionsShowPrompt(
            origin: String?,
            callback: android.webkit.GeolocationPermissions.Callback,
        ) {
            callback.invoke(origin, false, false)
        }
    }

    private fun openFromNewWindow(url: String) {
        val o = origin ?: return
        val action = NavigationGuard.decide(url, o, mainFrame = true, allowForeignInside = false)
        handleOutside(if (action == NavAction.INSIDE) NavAction.BROWSER else action, url)
    }

    private fun handleOutside(action: NavAction, url: String) {
        when (action) {
            NavAction.MAILTO -> sendCompose(ComposeMerge.merge(IntentParts(mailtoUri = url)))
            NavAction.BROWSER -> openCustomTab(url)
            NavAction.OTHER_APP -> try {
                startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE))
            } catch (_: ActivityNotFoundException) {
                toast(R.string.no_app)
            }
            NavAction.BLOCK -> Log.i(TAG, "Blocked navigation to a ${url.substringBefore(':')}: URL")
            NavAction.INSIDE -> Unit
        }
    }

    private fun openCustomTab(url: String) {
        // An OAuth sign-in returning to Rave: its bounce back to the app is expected (only this one).
        OAuthBounce.signInState(url)?.let { prefs.pendingSignIn = PendingSignIn(it, System.currentTimeMillis()) }
        try {
            CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(this, Uri.parse(url))
        } catch (_: ActivityNotFoundException) {
            toast(R.string.no_browser)
        }
    }

    private fun updateTopBar(url: String?) {
        val o = origin
        val target = Origin.of(url)
        val foreign = o != null && target != null && target != o
        topBar.visibility = if (foreign && setupView.visibility != View.VISIBLE) View.VISIBLE else View.GONE
        if (foreign) topTitle.text = target.host
    }

    private fun showMenu(anchor: View) {
        val menu = PopupMenu(this, anchor)
        menu.menu.add(0, MENU_RELOAD, 0, R.string.menu_reload)
        menu.menu.add(0, MENU_CHANGE_SERVER, 1, R.string.menu_change_server)
        menu.setOnMenuItemClickListener {
            when (it.itemId) {
                MENU_RELOAD -> webView?.reload()
                MENU_CHANGE_SERVER -> confirmChangeServer()
            }
            true
        }
        menu.show()
    }

    private fun showError(title: String, detail: String, diag: String?) {
        findViewById<TextView>(R.id.error_title).text = title
        findViewById<TextView>(R.id.error_detail).text = detail
        setDiag(diag)
        errorView.visibility = View.VISIBLE
        webView?.visibility = View.VISIBLE
        updateBack()
    }

    /** The small diagnostics line on the error screen (error name, network, probe result). */
    private fun setDiag(text: String?) {
        errorDiag.text = text ?: ""
        errorDiag.visibility = if (text.isNullOrEmpty()) View.GONE else View.VISIBLE
    }

    private fun diagText(status: String? = null): String = listOfNotNull(
        status,
        lastErrorLabel,
        getString(R.string.error_diag_network, networkWatcher.describe()),
        lastProbeError?.let { getString(R.string.error_diag_probe, it) },
    ).joinToString("\n")

    // ---------------------------------------------------------------- reconnecting

    private fun showingNetworkError(): Boolean = networkError && errorView.visibility == View.VISIBLE

    /** Where a new try goes: the page that failed, or the start page. */
    private fun retryTarget(o: Origin): String = mainFrameTarget?.takeIf { Origin.of(it) != null } ?: o.url(START_PATH)

    /** A main-frame load failed: retry quietly, recreate the WebView, or show the error screen. */
    private fun onMainFrameError(code: Int, description: CharSequence?, url: Uri) {
        // The TLS error screen stays (its load also ends in an error).
        if (errorView.visibility == View.VISIBLE && !networkError) return
        mainFrameFailed = true
        val label = LoadError.label(code, description)
        val transient = LoadError.isTransient(code, description)
        lastErrorLabel = label
        Log.i(TAG, "Load failed: $label on ${url.host} (transient=$transient; ${networkWatcher.describe()})")
        when (val next = reconnect.onLoadError(transient)) {
            is Reconnect.OnError.RetrySilently -> {
                Log.i(TAG, "Retrying quietly in ${next.delayMs} ms")
                // Not the WebView's own error page meanwhile.
                if (errorView.visibility != View.VISIBLE) webView?.visibility = View.INVISIBLE
                main.removeCallbacks(silentRetry)
                main.postDelayed(silentRetry, next.delayMs)
            }
            Reconnect.OnError.Recreate -> {
                Log.i(TAG, "The server answers the app but the WebView keeps failing: recreating the WebView")
                val o = origin ?: return
                val target = retryTarget(o)
                val keep = errorView.visibility == View.VISIBLE
                recreateWebView { loadMain(target, keepError = keep) }
            }
            Reconnect.OnError.ShowError -> {
                main.removeCallbacks(silentRetry)
                networkError = true
                showError(getString(R.string.error_load_title), "${description ?: label} (${url.host ?: url})", diagText())
                scheduleAutoRetry()
            }
        }
    }

    private fun onPageLoaded(view: WebView) {
        main.removeCallbacks(silentRetry)
        main.removeCallbacks(autoRetry)
        reconnect.onLoaded()
        view.visibility = View.VISIBLE
        if (showingNetworkError()) {
            Log.i(TAG, "Reconnected (${networkWatcher.describe()})")
            errorView.visibility = View.GONE
            updateBack()
        }
        networkError = false
        lastErrorLabel = null
        lastProbeError = null
    }

    /** A quiet retry of the page that failed (no probe: a network switch is usually over in a second). */
    private fun retryLoad(reason: String) {
        val o = origin ?: return
        val target = retryTarget(o)
        Log.i(TAG, "Loading again ($reason)")
        loadMain(target, keepError = errorView.visibility == View.VISIBLE)
    }

    private fun onRetryPressed() {
        Log.i(TAG, "Try again pressed")
        reconnect.restartBackoff()
        if (!networkError) {
            // The TLS screen: plain reload, as before.
            val o = origin ?: return
            loadMain(retryTarget(o))
            return
        }
        attemptReconnect("button", manual = true)
    }

    private fun onNetworkChanged(available: Boolean, reason: String) {
        // Chromium learns of the new network too; navigator.onLine follows this.
        webView?.setNetworkAvailable(available)
        if (!showingNetworkError()) return
        setDiag(diagText())
        if (available) {
            reconnect.restartBackoff()
            scheduleReconnect("network $reason", NETWORK_SETTLE_MS)
        }
    }

    private fun scheduleReconnect(reason: String, delayMs: Long) {
        if (!foreground) return
        Log.i(TAG, "Reconnect in $delayMs ms ($reason)")
        main.removeCallbacks(autoRetry)
        main.postDelayed(autoRetry, delayMs)
    }

    /** The next automatic try while the error shows (backoff), unless the app is in the background. */
    private fun scheduleAutoRetry() {
        if (!foreground || !showingNetworkError()) return
        val delay = reconnect.nextAutoDelay()
        if (delay == null) {
            Log.i(TAG, "No more automatic tries until the network changes or the app comes back")
            return
        }
        scheduleReconnect("backoff", delay)
    }

    /**
     * Asks the server with the app's own HTTP client on the current default network first; only
     * when it answers is the WebView loaded again (or recreated, see [Reconnect]). A [manual] try
     * loads the page even when the probe failed, so a probe that is wrong never locks the user out.
     */
    private fun attemptReconnect(reason: String, manual: Boolean = false) {
        val o = origin ?: return
        if (probing || webView == null || !showingNetworkError()) return
        main.removeCallbacks(autoRetry)
        probing = true
        val network = networkWatcher.activeNetwork()
        setDiag(diagText(getString(R.string.error_checking)))
        Log.i(TAG, "Reconnect ($reason): asking ${o.host} on ${networkWatcher.describe()}")
        io.execute {
            val problem: String? = try {
                fetchHealth(o, network, PROBE_TIMEOUT_MS)
                null
            } catch (e: IOException) {
                "${e.javaClass.simpleName}: ${e.message ?: ""}".trimEnd(':', ' ')
            } catch (e: RuntimeException) {
                e.javaClass.simpleName
            }
            main.post {
                probing = false
                if (isDestroyed || origin != o || !showingNetworkError()) return@post
                reconnect.onProbe(problem == null)
                lastProbeError = problem
                if (problem == null) {
                    Log.i(TAG, "The server answers; loading the page again")
                    webView?.setNetworkAvailable(true)
                    setDiag(diagText(getString(R.string.error_reconnecting)))
                    loadMain(retryTarget(o), keepError = true)
                } else {
                    Log.i(TAG, "The server does not answer: $problem")
                    setDiag(diagText())
                    if (manual) loadMain(retryTarget(o), keepError = true) else scheduleAutoRetry()
                }
            }
        }
    }

    /** A new WebView in place of the current one (renderer gone, or its network state stuck). */
    private fun recreateWebView(then: () -> Unit) {
        val old = webView ?: return
        main.removeCallbacks(silentRetry)
        content.removeView(old)
        old.destroy()
        webView = null
        loaded = false
        outbound.onPageGone()
        startWeb()
        then()
    }

    private fun sslReason(error: SslError): String = getString(
        when (error.primaryError) {
            SslError.SSL_UNTRUSTED -> R.string.ssl_untrusted
            SslError.SSL_EXPIRED -> R.string.ssl_expired
            SslError.SSL_NOTYETVALID -> R.string.ssl_not_yet_valid
            SslError.SSL_IDMISMATCH -> R.string.ssl_mismatch
            SslError.SSL_DATE_INVALID -> R.string.ssl_date_invalid
            else -> R.string.ssl_invalid
        },
    )

    // ---------------------------------------------------------------- bridge

    private fun onPageMessage(msg: PageMessage, reply: (String) -> Unit) {
        when (msg) {
            PageMessage.Ready -> {
                outbound.onReady(reply)
                outbound.send(BridgeProtocol.capabilities(bridgeLogin = BridgeLoginActivity.isSupported()))
                onReadyPush()
                updateBack()
            }
            PageMessage.PushEnable -> enablePush()
            PageMessage.PushDisable -> pushOff()
            is PageMessage.PushRegistered -> {
                if (msg.ok) {
                    prefs.pushEnabled = true
                    prefs.reregisterPending = false
                    prefs.pushRegisteredAt = System.currentTimeMillis()
                    maybeShowBadgeTip()
                } else if (PushPolicy.afterFailure(msg.error, lastAttemptNewToken) == PushPolicy.Plan.NEW_TOKEN) {
                    // Rave says the ref is no good: a new token and ref, once.
                    prefs.relayUrl?.let { registerPush(it, newToken = true) }
                } else {
                    prefs.pushEnabled = false
                    toast(getString(R.string.push_server_failed, msg.error ?: "?"))
                }
            }
            is PageMessage.CanGoBack -> {
                pageCanGoBack = msg.value
                updateBack()
            }
            is PageMessage.BackResult -> if (awaitingBackResult) {
                awaitingBackResult = false
                main.removeCallbacks(backTimeout)
                if (!msg.handled) fallbackBack()
            }
            is PageMessage.DownloadChunk -> downloads.onChunk(msg)
            is PageMessage.Unread -> {
                Notifier.applyUnread(applicationContext, msg.count)
                maybeOfferPush()
            }
            is PageMessage.BridgeLoginStart -> startBridgeLogin(msg.request)
            is PageMessage.Print -> {
                val o = origin ?: return
                printer.print(o, msg.title, msg.html) { e -> toast(getString(R.string.print_failed, e.message ?: "?")) }
            }
        }
    }

    /**
     * After the first sign-in on this device (the page reports unread counts only when signed in):
     * ask once whether to turn on notifications, instead of leaving it to Settings → Notifications.
     * Not asked when push cannot work here (no relay, no Play services) or is already on.
     */
    private fun maybeOfferPush() {
        if (!PushPolicy.offerAfterSignIn(prefs.pushEnabled, prefs.pushOffered)) {
            if (prefs.pushEnabled) prefs.pushOffered = true
            return
        }
        if (isFinishing || pushInFlight || PushRegistrar.unavailable(this, prefs.relayUrl) != null) return
        prefs.pushOffered = true
        AlertDialog.Builder(this)
            .setTitle(R.string.push_offer_title)
            .setMessage(R.string.push_offer_message)
            .setPositiveButton(R.string.push_offer_yes) { _, _ -> enablePush() }
            .setNegativeButton(R.string.push_offer_later, null)
            .show()
    }

    /**
     * ColorOS/OxygenOS show no icon badge until "App icon badges" is ticked in the app's
     * notification settings (apps cannot set it): say so once, with a way there.
     */
    private fun maybeShowBadgeTip() {
        if (prefs.badgeTipShown || !UnreadBadge.needsBadgeSettingTip(Build.MANUFACTURER) || isFinishing) return
        prefs.badgeTipShown = true
        AlertDialog.Builder(this)
            .setTitle(R.string.badge_tip_title)
            .setMessage(R.string.badge_tip_message)
            .setPositiveButton(R.string.badge_tip_open) { _, _ ->
                val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
                try {
                    startActivity(intent)
                } catch (_: ActivityNotFoundException) {
                    toast(R.string.no_app)
                }
            }
            .setNegativeButton(R.string.badge_tip_later, null)
            .show()
    }

    /** Opens a chat network's sign-in page for a bridge's cookies step (one at a time). */
    private fun startBridgeLogin(req: BridgeLogin.Request) {
        val status = when {
            bridgeLoginId != null -> BridgeProtocol.LoginStatus.BUSY
            !BridgeLoginActivity.isSupported() -> BridgeProtocol.LoginStatus.UNSUPPORTED
            else -> null
        }
        if (status != null) {
            outbound.send(BridgeProtocol.bridgeLoginResult(req.id, status))
            return
        }
        bridgeLoginId = req.id
        bridgeLoginLauncher.launch(
            Intent(this, BridgeLoginActivity::class.java).putExtra(BridgeLoginActivity.EXTRA_REQUEST, req.toJson()),
        )
    }

    private fun sendCompose(req: ComposeRequest) {
        if (req.isEmpty()) return
        outbound.send(BridgeProtocol.compose(req))
    }

    // ---------------------------------------------------------------- push

    private fun enablePush() {
        val o = origin ?: return
        if (pushInFlight) return
        pushInFlight = true
        io.execute {
            val relay = try {
                (fetchHealth(o) as? Health.Rave)?.pushRelay.also { prefs.relayUrl = it }
            } catch (_: IOException) {
                prefs.relayUrl
            }
            main.post {
                pushInFlight = false
                when (PushRegistrar.unavailable(this, relay)) {
                    PushRegistrar.Unavailable.NOT_BUILT -> toast(R.string.push_unavailable_build)
                    PushRegistrar.Unavailable.NO_PLAY_SERVICES -> toast(R.string.push_unavailable_play)
                    PushRegistrar.Unavailable.NO_RELAY -> toast(R.string.push_unavailable_relay)
                    null -> withNotificationPermission { granted ->
                        if (granted) registerPush(relay!!) else toast(R.string.push_permission_denied)
                    }
                }
            }
        }
    }

    private fun withNotificationPermission(then: (Boolean) -> Unit) {
        if (Build.VERSION.SDK_INT < 33 ||
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        ) {
            then(true)
            return
        }
        permissionResult = then
        permissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
    }

    /**
     * Each `ready`: register again when the token rotated or the keys were lost, when the last
     * registration is [PushPolicy.REFRESH_MS] old, and — asked once per process (app start) — when
     * the server no longer lists this device (then with a new token).
     */
    private fun onReadyPush() {
        if (!prefs.pushEnabled || pushInFlight) return
        val relay = prefs.relayUrl
        if (PushRegistrar.unavailable(this, relay) != null) return
        val o = origin ?: return
        if (listingCheckedThisProcess || !hasRaveSession()) {
            planPush(relay!!, listed = null)
            return
        }
        listingCheckedThisProcess = true
        pushInFlight = true
        val deviceId = prefs.deviceId
        io.execute {
            val listed = try {
                fetchDeviceListed(o, deviceId)
            } catch (_: IOException) {
                null
            }
            main.post {
                pushInFlight = false
                if (origin == o) planPush(relay!!, listed)
            }
        }
    }

    /** After a token rotation or lost keys, reported by the messaging service. */
    private fun maybeReregisterPush() {
        if (!prefs.pushEnabled || pushInFlight || !outbound.isReady) return
        val relay = prefs.relayUrl
        if (PushRegistrar.unavailable(this, relay) != null) return
        planPush(relay!!, listed = null)
    }

    private fun planPush(relay: String, listed: Boolean?) {
        when (PushPolicy.onReady(prefs.pushEnabled, prefs.reregisterPending, prefs.pushRegisteredAt, System.currentTimeMillis(), listed)) {
            PushPolicy.Plan.NONE -> Unit
            PushPolicy.Plan.REGISTER -> registerPush(relay)
            PushPolicy.Plan.NEW_TOKEN -> registerPush(relay, newToken = true)
        }
    }

    /**
     * Whether `GET /api/push/devices` (with the WebView's session and `X-Native-Device`) lists this
     * device; null when the answer is not a device list (signed out, an auth proxy, an error).
     */
    private fun fetchDeviceListed(o: Origin, deviceId: String): Boolean? {
        val url = o.url("/api/push/devices")
        val conn = URL(url).openConnection() as HttpURLConnection
        try {
            conn.connectTimeout = 15_000
            conn.readTimeout = 15_000
            conn.instanceFollowRedirects = false
            conn.setRequestProperty("Accept", "application/json")
            conn.setRequestProperty("X-Native-Device", deviceId)
            CookieManager.getInstance().getCookie(url)?.let { conn.setRequestProperty("Cookie", it) }
            if (conn.responseCode != 200) return null
            val body = conn.inputStream.use { readLimited(it, 256 * 1024) }?.toString(Charsets.UTF_8) ?: return null
            return PushPolicy.deviceListed(body)
        } finally {
            conn.disconnect()
        }
    }

    private fun registerPush(relay: String, newToken: Boolean = false) {
        if (pushInFlight) return
        pushInFlight = true
        lastAttemptNewToken = newToken
        val ctx = applicationContext
        io.execute {
            val result = runCatching { PushRegistrar.register(ctx, relay, newToken) }
            main.post {
                pushInFlight = false
                result.onSuccess {
                    outbound.send(it)
                }.onFailure {
                    val error = (it as? PushRegistrar.Failure)?.error
                    if (PushPolicy.afterFailure(error, newToken) == PushPolicy.Plan.NEW_TOKEN) {
                        // The relay says the ref is no good: a new token and ref, once.
                        registerPush(relay, newToken = true)
                        return@post
                    }
                    Log.w(TAG, "Push registration failed: ${it.message}")
                    toast(getString(R.string.push_failed, it.message ?: it.javaClass.simpleName))
                }
            }
        }
    }

    /** Push turned off in the page: no token, no registration left behind. */
    private fun pushOff() {
        prefs.pushEnabled = false
        prefs.reregisterPending = false
        prefs.pushRegisteredAt = 0L
        val ctx = applicationContext
        io.execute { PushRegistrar.deleteToken(ctx) }
    }

    /** The page signed out (Rave drops this device's registration): the FCM token goes too. */
    private fun onSignedOut() {
        prefs.pendingSignIn = null
        if (prefs.pushEnabled || prefs.pushTokenHash != null) pushOff()
    }

    // ---------------------------------------------------------------- intents

    private fun handleIntent(intent: Intent?) {
        intent ?: return
        val action = intent.action
        if (action == ACTION_CHANGE_SERVER) {
            confirmChangeServer()
            return
        }
        val o = origin
        if (o == null) {
            if (action != Intent.ACTION_MAIN && pendingBeforeSetup.size < 5) pendingBeforeSetup += intent
            return
        }
        val data = intent.data
        val scheme = data?.scheme?.lowercase()
        when {
            action == ACTION_OPEN -> {
                val hash = intent.getStringExtra(EXTRA_HASH)?.takeIf { BridgeProtocol.isSafeHash(it) }
                when {
                    !loaded -> ensureLoaded(hash)
                    hash != null -> outbound.send(BridgeProtocol.open(hash))
                }
            }
            action == Intent.ACTION_VIEW && scheme == OAuthBounce.SCHEME -> onOAuthBounce(data.toString(), o)
            (action == Intent.ACTION_VIEW || action == Intent.ACTION_SENDTO) && scheme == "mailto" ->
                sendCompose(ComposeMerge.merge(intentParts(intent)))
            action == Intent.ACTION_SEND || action == Intent.ACTION_SEND_MULTIPLE -> composeFromShare(intent)
        }
    }

    /**
     * Rave's bounce of an OAuth callback: taken only for the sign-in the app opened in the Custom
     * Tab (same `state`), once; every other deep link is ignored.
     */
    private fun onOAuthBounce(uri: String, o: Origin) {
        val pending = prefs.pendingSignIn
        if (pending == null || !OAuthBounce.isLive(pending, System.currentTimeMillis())) {
            if (pending != null) prefs.pendingSignIn = null
            Log.i(TAG, "OAuth bounce ignored: no sign-in pending")
            return
        }
        val url = OAuthBounce.accept(uri, o, pending, System.currentTimeMillis())
        if (url == null) {
            Log.w(TAG, "OAuth bounce ignored: not the pending sign-in")
            toast(R.string.bounce_invalid)
            return
        }
        prefs.pendingSignIn = null
        loadMain(url)
    }

    private fun intentParts(intent: Intent): IntentParts {
        fun addresses(key: String): List<String> =
            intent.getStringArrayExtra(key)?.filterNotNull() ?: intent.getStringExtra(key)?.let { listOf(it) } ?: emptyList()
        val html = intent.getStringExtra(Intent.EXTRA_HTML_TEXT)
        return IntentParts(
            mailtoUri = intent.data?.takeIf { it.scheme.equals("mailto", ignoreCase = true) }?.toString(),
            extraTo = addresses(Intent.EXTRA_EMAIL),
            extraCc = addresses(Intent.EXTRA_CC),
            extraBcc = addresses(Intent.EXTRA_BCC),
            extraSubject = intent.getStringExtra(Intent.EXTRA_SUBJECT),
            extraText = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString(),
            extraHtmlAsText = html?.let { HtmlCompat.fromHtml(it, HtmlCompat.FROM_HTML_MODE_LEGACY).toString().trim() },
        )
    }

    private fun composeFromShare(intent: Intent) {
        val parts = intentParts(intent)
        val uris = LinkedHashSet<Uri>()
        if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let { uris += it }
        } else {
            IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let { uris += it }
        }
        if (uris.isEmpty()) {
            intent.clipData?.let { clip -> for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let { uris += it } }
        }
        if (uris.isEmpty()) {
            sendCompose(ComposeMerge.merge(parts).copy(share = true))
            return
        }
        // Read at once: the grant to these URIs lasts only while this activity does.
        io.execute {
            val (files, rejected) = readAttachments(uris.toList())
            main.post {
                if (isDestroyed) return@post
                sendCompose(ComposeMerge.merge(parts, files).copy(share = true))
                if (rejected > 0) {
                    toast(resources.getQuantityString(R.plurals.attachments_rejected, rejected, rejected))
                }
            }
        }
    }

    private fun readAttachments(uris: List<Uri>): Pair<List<Attachment>, Int> {
        val files = ArrayList<Attachment>()
        var rejected = 0
        var total = 0L
        for (uri in uris) {
            if (AttachmentGuard.checkUri(uri.scheme, uri.authority, packageName) != null) {
                rejected++
                continue
            }
            try {
                var name: String? = null
                var size = -1L
                contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                    if (c.moveToFirst()) {
                        val ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        val si = c.getColumnIndex(OpenableColumns.SIZE)
                        if (ni >= 0 && !c.isNull(ni)) name = c.getString(ni)
                        if (si >= 0 && !c.isNull(si)) size = c.getLong(si)
                    }
                }
                if (size >= 0 && AttachmentGuard.checkSize(files.size, total, size) != null) {
                    rejected++
                    continue
                }
                val bytes = contentResolver.openInputStream(uri)?.use { readLimited(it, AttachmentGuard.MAX_FILE_BYTES.toInt()) }
                if (bytes == null || AttachmentGuard.checkSize(files.size, total, bytes.size.toLong()) != null) {
                    rejected++
                    continue
                }
                val safeName = AttachmentGuard.safeName(name ?: uri.lastPathSegment)
                val type = contentResolver.getType(uri)
                    ?: MimeTypeMap.getSingleton().getMimeTypeFromExtension(safeName.substringAfterLast('.', "").lowercase())
                files += Attachment(safeName, AttachmentGuard.safeType(type), bytes)
                total += bytes.size
            } catch (e: Exception) {
                Log.w(TAG, "Shared file not readable: ${e.javaClass.simpleName}")
                rejected++
            }
        }
        return files to rejected
    }

    // ---------------------------------------------------------------- camera for file inputs

    /**
     * A camera intent that writes to a new file in cache/capture/ (shared through the
     * FileProvider); the file is remembered until the chooser returns.
     */
    private fun captureIntent(kind: Capture.Kind): Intent? {
        if (kind == Capture.Kind.AUDIO) return Intent(MediaStore.Audio.Media.RECORD_SOUND_ACTION)
        val file = try {
            val dir = File(cacheDir, "capture").apply { mkdirs() }
            val cutoff = System.currentTimeMillis() - 24L * 60 * 60 * 1000
            dir.listFiles()?.forEach { if (it.lastModified() < cutoff) it.delete() }
            val stamp = java.text.SimpleDateFormat("yyyyMMdd_HHmmss", java.util.Locale.ROOT).format(java.util.Date())
            File(dir, Capture.fileName(kind, stamp))
        } catch (e: Exception) {
            Log.w(TAG, "No capture file: ${e.javaClass.simpleName}")
            return null
        }
        val uri = try {
            FileProvider.getUriForFile(this, "$packageName.files", file)
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "No capture URI: ${e.message}")
            return null
        }
        captureTargets += file to uri
        val action = if (kind == Capture.Kind.IMAGE) MediaStore.ACTION_IMAGE_CAPTURE else MediaStore.ACTION_VIDEO_CAPTURE
        return Intent(action).apply {
            putExtra(MediaStore.EXTRA_OUTPUT, uri)
            clipData = ClipData.newRawUri("", uri)
            addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    // ---------------------------------------------------------------- PDF preview

    /**
     * An attachment loading in a frame (Rave's preview dialog): fetched here with the WebView's
     * cookies. A PDF goes to [PdfViewerActivity] and the frame gets a placeholder page (WebView
     * would show net::ERR_FAILED); anything else is handed to the frame as fetched. On any failure
     * the WebView loads the URL itself, as before. Blocks; called on a WebView IO thread.
     */
    private fun interceptPdfPreview(url: String, headers: Map<String, String>?): WebResourceResponse? {
        if (!pdfOpens.shouldOpen(url, SystemClock.elapsedRealtime())) return pdfPlaceholder(url)
        var conn: HttpURLConnection? = null
        var handedOver = false
        try {
            conn = URL(url).openConnection() as HttpURLConnection
            conn.instanceFollowRedirects = false
            conn.connectTimeout = 20_000
            conn.readTimeout = 60_000
            CookieManager.getInstance().getCookie(url)?.let { conn.setRequestProperty("Cookie", it) }
            (webUserAgent ?: headers?.get("User-Agent"))?.let { conn.setRequestProperty("User-Agent", it) }
            headers?.get("Referer")?.let { conn.setRequestProperty("Referer", it) }
            val code = conn.responseCode
            if (code !in 200..299) {
                pdfOpens.forget(url)
                return null
            }
            val disposition = conn.getHeaderField("Content-Disposition")
            if (!PdfPreview.isPdf(conn.contentType, disposition)) {
                pdfOpens.forget(url)
                handedOver = true
                return passThrough(conn)
            }
            val length = conn.contentLengthLong
            if (length > PdfFiles.MAX_BYTES) {
                pdfOpens.forget(url)
                return null
            }
            val file = PdfFiles.newFile(this)
            if (!copyLimited(conn.inputStream, file, PdfFiles.MAX_BYTES)) {
                file.delete()
                pdfOpens.forget(url)
                return null
            }
            val name = PdfPreview.fileName(disposition)
            main.post {
                try {
                    startActivity(PdfViewerActivity.intent(this, file, name))
                } catch (e: Exception) {
                    Log.w(TAG, "PDF viewer not started: ${e.javaClass.simpleName}")
                    file.delete()
                }
            }
            return pdfPlaceholder(url)
        } catch (e: Exception) {
            Log.w(TAG, "PDF preview fetch failed: ${e.javaClass.simpleName}")
            pdfOpens.forget(url)
            return null
        } finally {
            if (!handedOver) conn?.disconnect()
        }
    }

    private fun pdfPlaceholder(url: String): WebResourceResponse {
        val html = PdfPreview.placeholderHtml(getString(R.string.pdf_opened_in_viewer), getString(R.string.pdf_open_again), url)
        return WebResourceResponse("text/html", "utf-8", 200, "OK", mapOf("Cache-Control" to "no-store"), html.byteInputStream())
    }

    /** The fetched response as is, for a non-PDF attachment in a frame (the WebView reads and closes it). */
    private fun passThrough(conn: HttpURLConnection): WebResourceResponse {
        val type = conn.contentType
        val mime = type?.substringBefore(';')?.trim()?.ifEmpty { null } ?: "application/octet-stream"
        val charset = type?.split(';')?.drop(1)?.map { it.trim() }
            ?.firstOrNull { it.startsWith("charset=", ignoreCase = true) }?.substringAfter('=')?.trim('"')
        val headers = LinkedHashMap<String, String>()
        conn.headerFields.forEach { (k, v) ->
            if (k == null || v.isNullOrEmpty()) return@forEach
            // The body is already decoded and its length may differ.
            if (k.equals("Content-Encoding", true) || k.equals("Content-Length", true) || k.equals("Transfer-Encoding", true)) return@forEach
            headers[k] = v.joinToString(", ")
        }
        val reason = conn.responseMessage?.takeIf { it.isNotBlank() } ?: "OK"
        val body = object : java.io.FilterInputStream(conn.inputStream) {
            override fun close() {
                try {
                    super.close()
                } finally {
                    conn.disconnect()
                }
            }
        }
        return WebResourceResponse(mime, charset, conn.responseCode, reason, headers, body)
    }

    // ---------------------------------------------------------------- downloads

    private fun onDownload(url: String, userAgent: String?, contentDisposition: String?, mimeType: String?) {
        withStoragePermission {
            when {
                url.startsWith("blob:") -> {
                    val wv = webView ?: return@withStoragePermission
                    if (Origin.of(url.removePrefix("blob:")) != origin) return@withStoragePermission
                    val id = downloads.startBlob(URLUtil.guessFileName(url, contentDisposition, mimeType))
                    wv.evaluateJavascript(Downloads.blobReaderScript(url, id), null)
                }
                url.startsWith("data:") -> downloads.data(url, mimeType)
                url.startsWith("https:") -> downloads.http(url, userAgent, contentDisposition, mimeType)
                else -> openCustomTab(url)
            }
        }
    }

    /** API 26–28 need WRITE_EXTERNAL_STORAGE for the public Downloads folder. */
    private fun withStoragePermission(then: () -> Unit) {
        if (Build.VERSION.SDK_INT >= 29 ||
            ContextCompat.checkSelfPermission(this, Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
        ) {
            then()
            return
        }
        permissionResult = { granted -> if (granted) then() else toast(R.string.download_storage_denied) }
        permissionLauncher.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
    }

    // ---------------------------------------------------------------- back

    private fun updateBack() {
        val webShown = webView != null && setupView.visibility != View.VISIBLE
        backCallback.isEnabled = webShown && (
            (pageCanGoBack && outbound.isReady) || webView?.canGoBack() == true
            )
    }

    private fun onBack() {
        if (pageCanGoBack && outbound.isReady) {
            awaitingBackResult = true
            outbound.send(BridgeProtocol.back())
            main.removeCallbacks(backTimeout)
            main.postDelayed(backTimeout, BACK_TIMEOUT_MS)
            return
        }
        fallbackBack()
    }

    private fun fallbackBack() {
        val wv = webView
        if (wv != null && wv.canGoBack()) {
            wv.goBack()
            return
        }
        backCallback.isEnabled = false
        onBackPressedDispatcher.onBackPressed()
    }

    // ---------------------------------------------------------------- server change

    private fun confirmChangeServer() {
        val message = origin?.let { getString(R.string.change_server_message, it.host) }
            ?: getString(R.string.change_server_message_none)
        AlertDialog.Builder(this)
            .setTitle(R.string.change_server_title)
            .setMessage(message)
            .setPositiveButton(R.string.change_server_confirm) { _, _ -> changeServer() }
            .setNegativeButton(R.string.cancel, null)
            .show()
    }

    /**
     * Forgets the server and everything the WebView stored: cookies, Web Storage and caches now;
     * the WebView's data directory (service workers, IndexedDB, Cache Storage) after a process
     * restart, before any WebView exists ([RaveApplication]).
     */
    private fun changeServer() {
        webView?.let { wv ->
            if (Origin.of(wv.url) == origin) wv.evaluateJavascript(CLEAR_SITE_SCRIPT, null)
            wv.clearCache(true)
            wv.clearHistory()
            wv.clearFormData()
        }
        outbound.clear()
        CookieManager.getInstance().removeAllCookies(null)
        CookieManager.getInstance().flush()
        WebStorage.getInstance().deleteAllData()
        prefs.resetServer()
        prefs.wipeWebViewPending = true
        origin = null
        showSetup()
        connectButton.isEnabled = false
        setupProgress.visibility = View.VISIBLE
        val ctx = applicationContext
        io.execute {
            PushRegistrar.deleteToken(ctx)
            PushKeys(ctx).delete()
            main.post { restartProcess() }
        }
    }

    private fun restartProcess() {
        val restart = Intent.makeRestartActivityTask(componentName)
        startActivity(restart)
        Runtime.getRuntime().exit(0)
    }

    // ---------------------------------------------------------------- misc

    private fun checkWebViewVersion() {
        val pkg = WebViewCompat.getCurrentWebViewPackage(this)
        val version = pkg?.versionName
        val major = version?.substringBefore('.')?.toIntOrNull()
        val tooOld = major == null || major < MIN_WEBVIEW_MAJOR ||
            !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)
        if (!tooOld || prefs.warnedWebView == (version ?: "none")) return
        prefs.warnedWebView = version ?: "none"
        AlertDialog.Builder(this)
            .setTitle(R.string.webview_old_title)
            .setMessage(getString(R.string.webview_old_message, version ?: "?"))
            .setPositiveButton(R.string.ok, null)
            .show()
    }

    private fun toast(res: Int) = toast(getString(res))

    private fun toast(text: String) {
        Toast.makeText(this, text, Toast.LENGTH_LONG).show()
    }

    companion object {
        private const val TAG = "Rave"
        const val ACTION_OPEN = "se.sensnology.rave.action.OPEN"
        const val ACTION_CHANGE_SERVER = "se.sensnology.rave.action.CHANGE_SERVER"
        const val EXTRA_HASH = "hash"
        private const val START_PATH = "/mail"
        private const val MIN_WEBVIEW_MAJOR = 120
        private const val BACK_TIMEOUT_MS = 600L
        private const val MENU_RELOAD = 1
        private const val MENU_CHANGE_SERVER = 2
        private const val NETWORK_SETTLE_MS = 1_500L
        private const val FOREGROUND_DELAY_MS = 500L
        private const val PROBE_TIMEOUT_MS = 8_000

        /** The server's device list was asked (on the first `ready`) since this process started. */
        private var listingCheckedThisProcess = false

        /** Best effort before the restart wipes the rest: this origin's service workers and caches. */
        private const val CLEAR_SITE_SCRIPT = """
            try { navigator.serviceWorker && navigator.serviceWorker.getRegistrations().then(function(rs) { rs.forEach(function(r) { r.unregister(); }); }); } catch (e) {}
            try { window.caches && caches.keys().then(function(ks) { ks.forEach(function(k) { caches.delete(k); }); }); } catch (e) {}
        """

        /** Copies at most [limit] bytes of [input] into [file]; false when the stream is longer. */
        fun copyLimited(input: InputStream, file: File, limit: Long): Boolean {
            input.use { src ->
                FileOutputStream(file).use { out ->
                    val buf = ByteArray(64 * 1024)
                    var total = 0L
                    while (true) {
                        val n = src.read(buf)
                        if (n < 0) return true
                        total += n
                        if (total > limit) return false
                        out.write(buf, 0, n)
                    }
                }
            }
        }

        /** Reads at most [limit] bytes; null when the stream is longer. */
        fun readLimited(input: InputStream, limit: Int): ByteArray? {
            val out = ByteArrayOutputStream()
            val buf = ByteArray(64 * 1024)
            var total = 0
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                total += n
                if (total > limit) return null
                out.write(buf, 0, n)
            }
            return out.toByteArray()
        }
    }
}
