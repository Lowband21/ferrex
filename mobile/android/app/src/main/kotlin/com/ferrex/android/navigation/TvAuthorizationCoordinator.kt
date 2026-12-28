package com.ferrex.android.navigation

import android.os.SystemClock
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
import com.ferrex.android.core.auth.tv.*
import com.ferrex.android.core.auth.enrollment.*
import com.ferrex.android.ui.auth.tv.TvSignInAction
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.atomic.AtomicBoolean

internal data class PhoneTvAuthorizationRootState(
    val generation: Long = 0,
    val visible: Boolean = false, val connecting: Boolean = false, val failed: Boolean = false,
    val binding: TvPhoneBinding? = null, val serverName: String = "", val accountName: String = "",
    val feature: TvPhoneApprovalState = TvPhoneApprovalState(), val initialCode: String? = null,
    val differentServer: Boolean = false, val nowMillis: Long = 0,
    val enrollmentActive: Boolean = false, val enrollment: EnrollmentState = EnrollmentState(),
    val remembering: Boolean = false, val rememberError: String? = null, val reviewedCode: String? = null,
) { override fun toString() = "PhoneTvAuthorizationRootState(redacted)" }
internal data class TvAuthorizationRootState(
    val generation: Long = 0,
    val passwordSelected: Boolean = false,
    val preparing: Boolean = false,
    val visible: Boolean = false, val connecting: Boolean = false, val failed: Boolean = false,
    val binding: TvServerBinding? = null, val serverName: String = "", val deviceName: String = "",
    val feature: TvSignInState = TvSignInState(),
) { override fun toString() = "TvAuthorizationRootState(redacted)" }

/** Application-owned commands and secrets. Routes attach presentation; they never own accepted jobs. */
internal class TvAuthorizationCoordinator(
    private val auth: AuthManager,
    /** The session and view of the connection lifecycle (D6). */
    private val sessions: StateFlow<SignedInSession?>, private val views: StateFlow<ConnectionView?>,
    private val interceptor: AuthInterceptor, parent: CoroutineScope,
    private val deviceName: String, private val appVersion: String,
    private val clock: TvClock = object : TvClock {
        override fun epochMillis() = System.currentTimeMillis()
        override fun elapsedMillis() = SystemClock.elapsedRealtime()
    },
    private val enrollmentStore: EnrollmentStore? = null,
) : AutoCloseable {
    private val scope = CoroutineScope(parent.coroutineContext + Dispatchers.Main.immediate)
    private val closed = AtomicBoolean()
    private data class PhoneAuthority(val origin: String, val account: String, val login: String, val session: String,
        val serverAuthSession: String?)
    private data class PhoneContext(val authority: PhoneAuthority, val location: TvServerLocation, val binding: TvPhoneBinding? = null)
    private val phoneContext = AtomicReference<PhoneContext?>(null)
    private var phoneGeneration = 0L
    private var phoneEntry = 0L
    private var rememberRequest = 0L
    private var pendingLink: TvAuthorizationLink? = null
    private var tvEntry = 0L
    private var tvLocation: TvServerLocation? = null
    private var tvExit: TvServerBinding? = null
    fun nameDevice(name: String) {
        auth.proposedDeviceName=name.take(128)
        if(!tvPreparing) tvMutable.value=tvMutable.value.copy(deviceName=auth.proposedDeviceName)
    }
    private var tvPreparing = false
    private val phoneMutable = MutableStateFlow(PhoneTvAuthorizationRootState())
    private val tvMutable = MutableStateFlow(TvAuthorizationRootState())
    val phone: StateFlow<PhoneTvAuthorizationRootState> = phoneMutable.asStateFlow()
    val tv: StateFlow<TvAuthorizationRootState> = tvMutable.asStateFlow()
    private fun phoneAuthority(): PhoneAuthority? = synchronized(interceptor) {
        if (closed.get()) null else sessions.value?.let { session ->
            session.loginGeneration?.let { generation ->
                val serverSession = auth.serverAuthSessionId.value?.takeIf { id ->
                    runCatching { canonicalUuid(id); id != "00000000-0000-0000-0000-000000000000" }.getOrDefault(false)
                }
                PhoneAuthority(session.serverUrl.trimEnd('/'), session.user.id, generation, session.sessionKey, serverSession)
            }
        }
    }
    private fun currentPhone(context: PhoneContext) = phoneContext.get() == context && phoneAuthority() == context.authority
    private fun currentPhone(binding: TvPhoneBinding) = phoneContext.get()?.let {
        it.binding == binding && currentPhone(it)
    } == true
    private val transport = OkHttpTvAuthorizationTransport(
        serverCurrent = { server -> !closed.get() && (auth.isCurrentTvAuthorization(server) || phoneContext.get()?.let {
            it.binding?.server == server && currentPhone(it)
        } == true) },
        capturePhone = { binding -> synchronized(interceptor) {
            if (!currentPhone(binding)) null else runCatching {
                val captured = interceptor.bindAuthRequest(binding.server.origin)
                captured.bearer?.let { bearer -> TvPhoneCredentials(bearer) {
                    currentPhone(binding) && interceptor.isCurrent(captured)
                } }
            }.getOrNull()
        } },
        locationCurrent = { location -> !closed.get() && (auth.tvAuthorizationLocation() == location || phoneContext.get()?.let {
            it.location == location && currentPhone(it)
        } == true) },
    )
    private val phoneController = TvPhoneApprovalController(transport, clock)
    private val tvController = TvSignInController(transport, TvSessionAdmission(auth::admitTvAuthorization), clock)

    private var enrollmentBinding: EnrollmentBinding? = null
    private val enrollment = enrollmentStore?.let { store -> EnrollmentController(OkHttpEnrollmentTransport { binding ->
        synchronized(interceptor) {
            if (!binding.current()) null else runCatching {
                val captured = interceptor.bindAuthRequest(binding.owner.origin)
                captured.bearer?.let { bearer -> TvPhoneCredentials(bearer) {
                    binding.current() && interceptor.isCurrent(captured)
                } }
            }.getOrNull()
        }
    }, store, clock::epochMillis) }

    init {
        enrollment?.let { controller -> scope.launch {
            controller.state.collect { value ->
                if (phoneMutable.value.enrollmentActive) phoneMutable.value = phoneMutable.value.copy(enrollment = value)
            }
        } }
        scope.launch {
            combine(sessions, views, auth.serverAuthSessionId) { _, view, _ -> view }.collect {
                val context = phoneContext.get()
                if (context != null && !currentPhone(context)) {
                    phoneEntry++; phoneContext.set(null); phoneController.bind(null)
                    enrollmentBinding = null; enrollment?.bind(null)
                    phoneMutable.value = PhoneTvAuthorizationRootState()
                }
                val location = tvLocation
                if (location != null && auth.tvAuthorizationLocation() != location) {
                    tvEntry++; tvLocation = null; tvExit = null; tvController.bind(null)
                    tvMutable.value = TvAuthorizationRootState(passwordSelected = tvMutable.value.passwordSelected && it?.state !is ConnectionState.NoServer)
                }
                if (pendingLink != null && phoneAuthority() != null) {
                    val link = pendingLink; pendingLink = null; openPhoneBound(link)
                }
            }
        }
        scope.launch { phoneController.state.collect { publishPhoneFeature() } }
        scope.launch { tvController.state.collect {
            publishTvFeature()
            settleTvExit()
        } }
        scope.launch {
            while (isActive && !closed.get()) {
                if (phoneMutable.value.visible) {
                    phoneController.tick(); publishPhoneFeature()
                }
                if (tvMutable.value.visible) {
                    tvController.tick(); publishTvFeature()
                    val state = tvController.state.value
                    if (state.stage == TvSignInStage.Approved && tvExit == null) scope.launch { tvController.redeem() }
                    else if (state.stage in setOf(TvSignInStage.Waiting, TvSignInStage.DeliveryUnknown, TvSignInStage.CancelUnknown, TvSignInStage.AbandonUnknown)
                        && clock.elapsedMillis() >= state.nextPollAtMillis) scope.launch { tvController.poll() }
                }
                delay(1000)
            }
        }
    }
    private fun publishPhoneFeature() {
        val context = phoneContext.get() ?: return
        if (!currentPhone(context)) return
        phoneMutable.value = phoneMutable.value.copy(feature = phoneController.state.value, nowMillis = clock.elapsedMillis())
    }
    private fun publishTvFeature() {
        if (closed.get()) return
        val binding = tvMutable.value.binding ?: return
        if (!auth.isCurrentTvAuthorization(binding)) return
        tvMutable.value = tvMutable.value.copy(feature = tvController.state.value)
    }
    fun openPhone() { scope.launch { openPhoneBound(null) } }
    fun phoneVisibleForCurrentSession() = phoneMutable.value.visible && phoneContext.get()?.let(::currentPhone) == true
    fun acceptLink(raw: String?) {
        if (closed.get()) return
        val link = raw?.let(TvAuthorizationLink::parse) ?: return
        scope.launch {
            if (closed.get()) return@launch
            if (phoneAuthority() == null) pendingLink = link else openPhoneBound(link)
        }
    }
    private suspend fun openPhoneBound(link: TvAuthorizationLink?) {
        rememberRequest++
        val authority = phoneAuthority() ?: return
        val entry = ++phoneEntry
        val existing = phoneContext.get()?.takeIf { it.authority == authority && currentPhone(it) && it.binding != null }
        if (existing != null) {
            phoneMutable.value = phoneMutable.value.copy(generation = entry, visible = true,
                initialCode = link?.takeIf { it.matches(existing.binding!!.server) }?.code,
                differentServer = link != null && !link.matches(existing.binding!!.server))
            return
        }
        val context = PhoneContext(authority, TvServerLocation(authority.origin, ++phoneGeneration))
        phoneContext.set(context); phoneController.bind(null)
        phoneMutable.value = PhoneTvAuthorizationRootState(generation = entry, visible = true, connecting = true)
        val serverSession = authority.serverAuthSession ?: run {
            // An unknown server session cannot own review handles. Retain only the error entry.
            phoneMutable.value = phoneMutable.value.copy(connecting = false, failed = true); return
        }
        val result = transport.discoverCapabilities(context.location)
        if (entry != phoneEntry || !currentPhone(context)) return
        val capabilities = (result as? TvResult.Ok)?.value
        val server = capabilities?.let { cap -> runCatching { TvServerBinding(authority.origin, cap.server_id, context.location.generation) }.getOrNull()?.takeIf(cap::supported) }
        if (server == null) { phoneMutable.value = PhoneTvAuthorizationRootState(generation = entry, visible = true, failed = true); return }
        val binding = TvPhoneBinding(server, authority.account, serverSession)
        phoneContext.set(context.copy(binding = binding)); phoneController.bind(binding)
        val user = sessions.value?.user ?: return
        phoneMutable.value = PhoneTvAuthorizationRootState(generation = entry, visible = true, binding = binding,
            serverName = authority.origin, accountName = user.displayName ?: user.username,
            feature = phoneController.state.value, initialCode = link?.takeIf { it.matches(server) }?.code,
            differentServer = link != null && !link.matches(server), nowMillis = clock.elapsedMillis())
        val saved = withContext(Dispatchers.IO) { runCatching { enrollmentStore?.read() } }
        if (currentPhone(binding) && entry == phoneEntry && !phoneMutable.value.differentServer &&
            (saved.isFailure || saved.getOrNull() != null)) beginEnrollment(phoneMutable.value)
    }
    fun rememberPhone(frame: PhoneTvAuthorizationRootState, password: String, code: String = "", provider: Boolean = false) {
        if (if (provider) code.isBlank() else password.isEmpty()) return
        scope.launch {
            if (!currentPhoneFrame(frame) || frame.differentServer || phoneMutable.value.remembering ||
                !(frame.enrollmentActive && frame.enrollment.stage == EnrollmentStage.Password ||
                    frame.feature.stage == TvPhoneStage.Unavailable && frame.feature.failure == TvFailure.Denied)) return@launch
            val expected = sessions.value ?: return@launch
            val request = ++rememberRequest
            phoneMutable.value = phoneMutable.value.copy(remembering = true, rememberError = null)
            val result = auth.rememberDeviceWithPassword(password, expected, code, provider)
            if (closed.get() || request != rememberRequest) return@launch
            // The new login is the lifecycle's to verify: wait for the session it binds.
            val active = if (result !is com.ferrex.android.core.auth.LoginResult.Success) sessions.value
                else withTimeoutOrNull(com.ferrex.android.core.connection.CONNECTION_REQUEST_TIMEOUT_MS) {
                    sessions.first { it != null && it.user.id == expected.user.id && it.authority.epoch != expected.authority.epoch }
                }
            if (closed.get() || request != rememberRequest) return@launch
            if (result is com.ferrex.android.core.auth.LoginResult.Success && active?.user?.id == expected.user.id &&
                active.serverUrl == expected.serverUrl) {
                // New session gets a fresh review. Never carry an old review handle or approve automatically.
                openPhoneBound(null)
                if (phoneMutable.value.visible && phoneMutable.value.binding?.accountId == expected.user.id) {
                    val code = frame.enrollment.code ?: frame.reviewedCode
                    phoneMutable.value = phoneMutable.value.copy(initialCode = code, reviewedCode = code)
                    if (frame.enrollmentActive) beginEnrollment(phoneMutable.value)
                }
            } else if (phoneMutable.value.visible && phoneMutable.value.binding == frame.binding &&
                frame.binding?.let(::currentPhone) == true) {
                phoneMutable.value = phoneMutable.value.copy(remembering = false,
                    rememberError = (result as? com.ferrex.android.core.auth.LoginResult.Error)?.message ?: "Sign-in could not be verified. Try again.")
            }
        }
    }
    fun startEnrollment(frame: PhoneTvAuthorizationRootState) { scope.launch {
        if (currentPhoneFrame(frame) && !frame.differentServer &&
            frame.feature.stage == TvPhoneStage.Unavailable && frame.feature.failure == TvFailure.Denied) beginEnrollment(frame)
    } }
    private suspend fun beginEnrollment(frame: PhoneTvAuthorizationRootState) {
        val controller = enrollment
        if (!currentPhoneFrame(frame) || frame.differentServer) return
        phoneMutable.value = phoneMutable.value.copy(enrollmentActive = true,
            enrollment = EnrollmentState(EnrollmentStage.Loading, code = frame.reviewedCode))
        val identity = auth.authenticatedDeviceIdentity()
        val server = frame.binding?.server
        if (controller == null || server == null) {
            phoneMutable.value = phoneMutable.value.copy(enrollment = EnrollmentState(EnrollmentStage.Unavailable,
                message = "Phone enrollment is unavailable in this session. Reopen TV sign-in.", code = frame.reviewedCode)); return
        }
        if (identity == null) {
            phoneMutable.value = phoneMutable.value.copy(enrollment = EnrollmentState(EnrollmentStage.Password,
                message = "Register this phone before enrolling it with your account PIN.", code = frame.reviewedCode)); return
        }
        val proof = try { auth.enrollmentProof(identity) } catch (_: Exception) { null }
        if (!currentPhoneFrame(frame)) return
        if (proof == null) {
            phoneMutable.value = phoneMutable.value.copy(enrollment = EnrollmentState(EnrollmentStage.Unavailable,
                message = "The phone's saved device key could not be opened. Check device storage before retrying.", code = frame.reviewedCode)); return
        }
        val owner = EnrollmentOwner(identity.serverUrl.trimEnd('/'), server.serverId, identity.accountId,
            identity.serverAuthSessionId, identity.deviceSessionId, identity.clientDeviceId,
            identity.loginGeneration, TvProof.digest(proof.signer.publicKeyBase64.toByteArray()))
        val bound = EnrollmentBinding(owner, proof.signer) {
            !closed.get() && auth.authenticatedDeviceIdentity() == identity &&
                phoneContext.get()?.binding?.server == server
        }
        enrollmentBinding = bound; controller.bind(bound); controller.open(frame.reviewedCode)
    }
    fun refreshEnrollment(frame: PhoneTvAuthorizationRootState, plain: Boolean = false) { scope.launch {
        if (!currentPhoneFrame(frame) || !frame.enrollmentActive || frame.enrollment != phoneMutable.value.enrollment || frame.enrollment.busy) return@launch
        if (enrollmentBinding?.current() == true) enrollment?.refresh(plain) else beginEnrollment(frame)
    } }
    fun submitEnrollment(frame: PhoneTvAuthorizationRootState, pin: CharArray, confirmation: CharArray) { scope.launch {
        try {
            if (currentPhoneFrame(frame) && frame.enrollmentActive && frame.enrollment == phoneMutable.value.enrollment && enrollmentBinding?.current() == true)
                enrollment?.submit(pin, confirmation)
        } finally { pin.fill('\u0000'); confirmation.fill('\u0000') }
    } }
    fun leaveEnrollment(frame: PhoneTvAuthorizationRootState) { scope.launch {
        if (!currentPhoneFrame(frame) || !frame.enrollmentActive || frame.enrollment != phoneMutable.value.enrollment ||
            frame.enrollment.busy || phoneMutable.value.remembering) return@launch
        val binding = frame.binding ?: return@launch
        // Leaving presentation never deletes an uncertain operation's durable receipt.
        phoneController.bind(null); phoneController.bind(binding)
        phoneMutable.value = phoneMutable.value.copy(generation = ++phoneEntry, enrollmentActive = false,
            enrollment = EnrollmentState(), feature = phoneController.state.value, initialCode = frame.enrollment.code,
            reviewedCode = frame.enrollment.code)
    } }
    fun finishEnrollment(frame: PhoneTvAuthorizationRootState) { scope.launch {
        if (!currentPhoneFrame(frame) || frame.enrollment != phoneMutable.value.enrollment || frame.enrollment.stage != EnrollmentStage.Trusted ||
            enrollmentBinding?.current() != true || frame.enrollment.status?.trusted != true) return@launch
        val code = frame.enrollment.code
        val binding = frame.binding ?: return@launch
        phoneController.bind(null); phoneController.bind(binding)
        enrollment?.bind(null); enrollmentBinding = null
        phoneMutable.value = phoneMutable.value.copy(generation = ++phoneEntry, enrollmentActive = false,
            enrollment = EnrollmentState(), feature = phoneController.state.value, initialCode = code, reviewedCode = code)
    } }
    fun closePhone() { scope.launch { rememberRequest++; phoneEntry++; phoneMutable.value = phoneMutable.value.copy(visible = false) } }
    private fun currentPhoneFrame(frame: PhoneTvAuthorizationRootState) = frame.visible && phoneMutable.value.visible &&
        frame.generation == phoneMutable.value.generation && frame.binding?.let(::currentPhone) == true && frame.feature == phoneController.state.value
    fun review(frame: PhoneTvAuthorizationRootState, code: String) { scope.launch {
        if (currentPhoneFrame(frame) && !frame.differentServer && !phoneMutable.value.remembering) {
            val normalized = normalizeTvCode(code) ?: return@launch
            phoneMutable.value = phoneMutable.value.copy(reviewedCode = normalized)
            phoneController.reviewCode(normalized)
        }
    } }
    fun decide(frame: PhoneTvAuthorizationRootState, approve: Boolean) { scope.launch { if (currentPhoneFrame(frame)) phoneController.decide(approve) } }
    fun checkDecision(frame: PhoneTvAuthorizationRootState) { scope.launch { if (currentPhoneFrame(frame)) phoneController.checkDecision() } }

    fun openTv() { scope.launch {
        if (closed.get()) return@launch
        // A sign-out storage could not save blocks the QR flow until it is written: opening it retries.
        auth.finishPendingClear()
        val location = auth.tvAuthorizationLocation() ?: run {
            // No QR flow on this connection: the password form shows why instead of a loading screen.
            tvEntry++; tvMutable.value = tvMutable.value.copy(visible = false, passwordSelected = true); return@launch
        }
        if (tvLocation == location && tvMutable.value.binding != null) {
            tvMutable.value = tvMutable.value.copy(generation = ++tvEntry, visible = true, passwordSelected = false); return@launch
        }
        if (tvLocation == location && tvMutable.value.visible && tvMutable.value.connecting) return@launch
        val entry = ++tvEntry; tvLocation = location; tvExit = null; tvController.bind(null)
        tvMutable.value = TvAuthorizationRootState(generation = entry, visible = true, connecting = true, serverName = location.origin, deviceName = auth.proposedDeviceName)
        val result = transport.discoverCapabilities(location)
        if (closed.get() || entry != tvEntry || auth.tvAuthorizationLocation() != location) return@launch
        val binding = (result as? TvResult.Ok)?.value?.let { auth.bindTvAuthorizationServer(location, it) }
        if (binding == null) { tvMutable.value = tvMutable.value.copy(connecting = false, failed = true); return@launch }
        tvController.bind(binding)
        tvMutable.value = TvAuthorizationRootState(generation = entry, visible = true, binding = binding, serverName = location.origin,
            deviceName = auth.proposedDeviceName, feature = tvController.state.value)
    } }
    fun tvAction(frame: TvAuthorizationRootState, action: TvSignInAction) { scope.launch {
        if (closed.get()) return@launch
        if (!tvMutable.value.visible || frame.generation != tvMutable.value.generation || frame.binding != tvMutable.value.binding || frame.feature != tvController.state.value) return@launch
        val binding = tvMutable.value.binding
        if (action in setOf(TvSignInAction.Back, TvSignInAction.UsePassword)) {
            if (binding == null) { tvEntry++; tvMutable.value = tvMutable.value.copy(visible = false, passwordSelected = true); return@launch }
            tvExit = binding; settleTvExit(); return@launch
        }
        if (binding == null || !auth.isCurrentTvAuthorization(binding)) return@launch
        when (action) {
            TvSignInAction.Start -> {
                if (tvPreparing) return@launch
                tvPreparing = true
                try {
                    tvMutable.value = tvMutable.value.copy(failed = false, preparing = true)
                    val proof = auth.prepareTvProofIdentity() ?: run {
                        tvMutable.value = tvMutable.value.copy(failed = true); return@launch
                    }
                    if (!auth.isCurrentTvAuthorization(binding) || !tvMutable.value.visible ||
                        tvMutable.value.generation != frame.generation || tvMutable.value.passwordSelected) return@launch
                    val device = TvDevice(proof.deviceId, "ed25519", proof.signer.publicKeyBase64, "android", appVersion,
                        auth.proposedDeviceName, null, "FerrexAndroid/$appVersion", true)
                    tvController.start(device, proof.signer)
                } finally { tvPreparing = false; tvMutable.value = tvMutable.value.copy(preparing = false) }
            }
            TvSignInAction.RetryCreate -> tvController.retryCreate()
            TvSignInAction.CheckStatus -> tvController.poll()
            TvSignInAction.RetryAdmission -> tvController.admit()
            TvSignInAction.Cancel -> tvController.cancel()
            TvSignInAction.Abandon -> tvController.abandon()
            else -> Unit
        }
        publishTvFeature()
    } }
    private suspend fun settleTvExit() {
        if (closed.get()) return
        val binding = tvExit ?: return
        if (!auth.isCurrentTvAuthorization(binding)) { tvExit = null; return }
        val state = tvController.state.value
        when {
            state.stage in setOf(TvSignInStage.Idle, TvSignInStage.Terminal, TvSignInStage.Expired, TvSignInStage.Unavailable) -> {
                tvExit = null; tvMutable.value = tvMutable.value.copy(visible = false, passwordSelected = true)
            }
            state.stage in setOf(TvSignInStage.Waiting, TvSignInStage.Approved) -> tvController.cancel()
            state.stage in setOf(TvSignInStage.DeliveryUnknown, TvSignInStage.AdmissionRequired) && state.status?.state == TvState.Issued -> tvController.abandon()
            // Creating/redeeming/admitting settle first. Unknown effects stay attached for readback
            // or the same explicit terminal action; no blind replay or navigation on uncertainty.
        }
    }
    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        tvMutable.value.binding?.let(auth::releaseTvAuthorizationServer)
        phoneContext.set(null); phoneController.bind(null); tvController.bind(null)
        enrollmentBinding = null; enrollment?.bind(null)
        pendingLink = null; tvExit = null
        phoneMutable.value = PhoneTvAuthorizationRootState()
        tvMutable.value = TvAuthorizationRootState()
    }
}
