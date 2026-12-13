import Foundation
import Observation
import FerrexPresentationCore
import FerrexPresentationFfi

/// The phone shell's navigation owner (Android `PhoneShellViewModel` and
/// `AndroidNavigation`): one `NavigationHandle(form: .phone)`, stepped in order on
/// the main actor. Rust decides the stack, caller tokens, the playback layer,
/// Back (D14, D15) and what is stored (I5); the shell renders `view` and carries
/// out each step's `effects` after publishing it:
///
/// - `Restore`: the returning frame's anchor and focus, taken once with `takeAnchor(for:)`.
/// - `Persist`: the stored stack plus the shell envelope, written to the
///   account-scoped `ShellStateStore` (files, not the Keychain).
/// - `ResolveRestore`: the `ShellRestoreReader`'s reads, answered by one `Effect` step.
/// - `StopPlayback`: the player slot's `stopPlayback(_:)`.
/// - `CloseDiagnostics`, `ExitApp`: nothing. Hosts close their own layers before
///   Back, and an iOS app does not exit.
///
/// An event sent while effects run (a player stopping synchronously) is stepped
/// after them, in order. Views reach the model through the environment:
/// `@Environment(PhoneShellModel.self) private var shell`. Capture `view.caller`
/// before asynchronous work and pass it as `caller:`; Rust drops late actions.
///
/// The Session slice binds it with `follow(_:)` (U2's `NativeSessionState`,
/// through `ShellSessionPhase`). Until then it is unbound (`Bind(nil)`), reads and
/// writes nothing, and every navigation call still works.
@MainActor
@Observable
public final class PhoneShellModel {
    /// What the shell shows; Rust publishes a new one only when it changes.
    public private(set) var view: NavView
    /// The handle's revision of `view`.
    public private(set) var revision: UInt64
    /// The latest step's work for the host, already carried out.
    public private(set) var effects: [NavEffect]
    /// The account navigation is bound to; nil while unbound.
    public private(set) var scope: ShellAccountScope? = nil
    /// Counts Restores of the frame on top: a slice re-reads `takeAnchor(for:)` when
    /// it changes, also when the same frame returns (a playback layer closing over it).
    public private(set) var restores = 0

    /// The admitted shell envelope (library and search state, viewports); nil while
    /// unbound or while a stored one waits for its reads. A viewport moved by a
    /// scroll frame is kept without notifying readers (Android: notifying for it
    /// recomposed the whole Home screen on every frame).
    public var envelope: ShellEnvelope? {
        _ = envelopeRevision
        return envelopeStorage
    }

    /// The player's slot; nil until the player slice is wired in.
    public var playback: (any ShellPlaybackSlot)? = nil
    /// The header's More actions; nil hides the menu.
    public var menu: (any ShellMenuSource)? = nil
    /// The Home header's connection indicator; nil hides it.
    public var connection: (any ShellConnectionSource)? = nil
    /// A root surface's own page stack, popped by system Back first; nil for none.
    @ObservationIgnored public var rootStack: (any ShellRootStack)? = nil
    /// Called once each time an envelope is admitted (a bound account's fresh
    /// one, or a stored one once its stack's reads finish): slices adopt their
    /// fields from it here, never by observing `envelope`, whose own changes
    /// (`changeEnvelope`) would otherwise feed back into them.
    @ObservationIgnored public var onAdmit: (@MainActor (ShellEnvelope) -> Void)? = nil

    private let handle: NavigationHandle
    private let clock: any PresentationClock
    private let store: (any ShellStateStore)?
    private let reader: (any ShellRestoreReader)?
    /// The first step, which published the first view.
    let initialStep: NavStep

    private var envelopeRevision = 0
    @ObservationIgnored private var envelopeStorage: ShellEnvelope? = nil
    @ObservationIgnored private var envelopeUnsaved = false
    /// A stored envelope waiting for its stack's reads.
    @ObservationIgnored private var pendingEnvelope: ShellEnvelope? = nil
    @ObservationIgnored private var suspendedOwner: ShellStoreScope?
    @ObservationIgnored private var preservingNavigation = false
    /// The authority the latest Bind carried.
    @ObservationIgnored private var authority: Authority? = nil
    /// The frames the stored stack holds, root first (Rust's reading of the stored bytes).
    @ObservationIgnored private var storedFrames: [FrameId] = []
    @ObservationIgnored private var routes = ShellFrameMemory<String>()
    @ObservationIgnored private var titles = ShellFrameMemory<String>()
    @ObservationIgnored private var anchors = ShellFrameMemory<ViewportAnchor>()
    @ObservationIgnored private var focuses = ShellFrameMemory<String>()
    @ObservationIgnored private var seen = ShellFrameMemory<Bool>()
    @ObservationIgnored private var leaving: ShellLeavingPlace? = nil
    @ObservationIgnored private var queue: [ShellQueuedEvent] = []
    @ObservationIgnored private var stepping = false
    @ObservationIgnored private var readTask: Task<Void, Never>? = nil

    private static let navigationStoreSlot = navigationSlot()

    /// An unbound shell at Home that stores its state in Application Support once
    /// bound. Restore stays off until a reader is passed (`ShellRestoreReader`).
    public convenience init(clock: any PresentationClock = HostPresentationClock()) {
        self.init(clock: clock, store: FileShellStateStore(), restoreReader: nil)
    }

    /// An unbound shell at Home. `store` nil stores nothing; `restoreReader` nil
    /// never offers a stored stack.
    public convenience init(clock: any PresentationClock = HostPresentationClock(),
                            store: (any ShellStateStore)?, restoreReader: (any ShellRestoreReader)?) {
        self.init(clock: clock, store: store, restoreReader: restoreReader, first: .bind(authority: nil), at: nil)
    }

    /// A shell whose first step is `event` at `now` (corpus replays start from a
    /// fresh handle). Its effects are carried out like any other step's.
    init(clock: any PresentationClock, store: (any ShellStateStore)?, restoreReader: (any ShellRestoreReader)?,
         first event: NavEvent, at now: Now?) {
        let handle = NavigationHandle(form: .phone)
        let step = handle.step(event: event, now: now ?? clock.now())
        guard let view = step.view else {
            preconditionFailure("NavigationHandle publishes its view on the first step")
        }
        self.handle = handle
        self.clock = clock
        self.store = store
        self.reader = restoreReader
        self.initialStep = step
        self.view = view
        self.revision = step.revision
        self.effects = step.effects
        if case .bind(let bound) = event { authority = bound }
        remember(view)
        execute(step.effects, after: event, known: [], before: nil)
    }

    // MARK: Session

    /// Follows the app's session (the one method the Session slice calls on every
    /// change of `NativeSessionState`, through `ShellSessionPhase.init`).
    ///
    /// - `ready`: binds the account, then its permitted libraries, then delivers
    ///   what it stored, once per account and server (Android's order). A new
    ///   epoch or corpus of the same account keeps the frames; Rust reads them back.
    /// - `pending`: nothing changes.
    /// - `signedOut`: unbinds; the stack returns to Home and the old account's
    ///   stored state is removed, also a stored stack still waiting for its reads.
    public func follow(_ phase: ShellSessionPhase) {
        switch phase {
        case .pending: break
        case .signedOut: unbind()
        case .ready(let next): bind(next)
        }
    }

    private func bind(_ next: ShellAccountScope) {
        guard next != scope else { return }
        if let previous = scope, previous.storeScope == next.storeScope,
           previous.identity != next.identity {
            // A new login of the same account starts over.
            unbind()
        } else if let previous = scope, reader != nil, previous.identity == next.identity,
                  !previous.hasSameAccess(as: next) {
            suspendAccess()
        }
        suspendedOwner = nil
        let previous = scope
        let sameAccount = previous?.storeScope == next.storeScope
        if previous?.authority != next.authority {
            // Rust reads again under the new authority; the old read answers nothing.
            cancelRead()
        }
        scope = next
        if !sameAccount {
            forgetFrames()
            setEnvelope(nil)
        }
        apply(.bind(authority: next.authority))
        apply(.permitted(libraries: next.permittedLibraries))
        guard !sameAccount else {
            // A stored stack the user walked away from (Rust abandoned the candidate)
            // left no envelope; the same account keeps a usable one (Android publishes
            // its pending envelope here).
            if view.restore == .idle, envelopeStorage == nil { publishAbandoned(for: next) }
            return
        }
        // Another account or server: what it stored is offered once.
        let stored = storedState(for: next)
        pendingEnvelope = stored.envelope
        storedFrames = navigationStoredFrames(bytes: stored.navigation)
        apply(.restored(slot: Self.navigationStoreSlot, bytes: stored.navigation))
        if view.restore == .idle {
            // Nothing stored, or nothing admissible: the shell starts fresh with the stack.
            pendingEnvelope = nil
            publish(ShellEnvelopeDraft.fresh(next.identity))
        }
    }

    /// Remove all displayed data immediately. Keep only the separately
    /// login-bound bytes for a new candidate read when the grant returns.
    func suspendAccess() {
        guard let scope else { return }
        suspendedOwner = scope.storeScope
        preservingNavigation = true
        defer { preservingNavigation = false }
        cancelRead()
        self.scope = nil
        setEnvelope(nil)
        forgetFrames()
        apply(.bind(authority: nil))
    }

    private func forgetFrames() {
        storedFrames = []
        routes = ShellFrameMemory()
        titles = ShellFrameMemory()
        anchors = ShellFrameMemory()
        focuses = ShellFrameMemory()
        seen = ShellFrameMemory()
        leaving = nil
    }

    private func unbind() {
        let owner = scope?.storeScope ?? suspendedOwner ?? authority.map(Self.storeScope)
        guard owner != nil else { return }
        suspendedOwner = nil
        cancelRead()
        forgetFrames()
        scope = nil
        setEnvelope(nil)
        apply(.bind(authority: nil))
        if let owner { clear(owner) }
    }

    /// The stored stack and envelope for `next`, when restore is on and both
    /// belong to this login. Anything else stored for the account (another
    /// login's state, unreadable bytes) is removed and never offered.
    /// A stack whose envelope is missing or unreadable is still offered, with a
    /// fresh envelope once admitted (Android restores the stack the same way).
    private func storedState(for next: ShellAccountScope) -> (navigation: Data, envelope: ShellEnvelope?) {
        guard reader != nil, next.storesState, let store else { return (Data(), nil) }
        let owner = next.storeScope
        guard let navigation = store.read(.navigation, scope: owner),
              store.read(.navigationBinding, scope: owner) == next.navigationBinding(navigation) else {
            clear(owner)
            return (Data(), nil)
        }
        let envelope = store.read(.envelope, scope: owner).flatMap { shellEnvelopeDecode(bytes: $0) }
        if let envelope, envelope.identity != next.identity {
            // Another login's state: its stack is that login's too.
            clear(owner)
            return (Data(), nil)
        }
        return (navigation, envelope)
    }

    /// Reads a stored stack's items again after its reads failed.
    public func retryRestore() {
        guard scope != nil, view.restore == .failed else { return }
        apply(.retryRestore)
    }

    /// A state save (scene leaving the foreground): the top frame's noted anchor
    /// crosses as one `Observe`, and an envelope changed by scroll frames is written.
    public func saveState() {
        guard scope != nil else { return }
        if view.restore == .idle, let leaving, leaving.caller == view.caller {
            apply(.observe(caller: view.caller, anchor: leaving.anchor, focus: leaving.focus))
        }
        if envelopeUnsaved { saveEnvelope() }
    }

    // MARK: Navigation

    /// A top-level destination was chosen: frames above the old root are dropped
    /// and the new root returns with its remembered anchor (SHELL-01).
    public func select(_ destination: NavDestination) {
        let place = leavingPlace(for: view.caller)
        apply(.selectDestination(destination: destination, anchor: place.anchor, focus: place.focus))
    }

    /// Opens `surface` above the frame `caller` names (the top frame by default),
    /// under `destination` (default: the caller's). `route` is the host route the
    /// frame shows, stored with it (at most 8 KiB); `title` labels it for Back.
    /// Returns whether it opened: an open from a frame no longer on top, with a key
    /// that is not a UUID, or for a library the account may not see opens nothing.
    @discardableResult
    public func open(_ surface: Surface, under destination: NavDestination? = nil, caller: CallerToken? = nil,
                     route: String? = nil, title: String? = nil) -> Bool {
        let caller = caller ?? view.caller
        guard caller == view.caller, surface.shellKeysAreValid, permits(surface) else { return false }
        let before = view.top.id
        let place = leavingPlace(for: caller)
        enqueue(ShellQueuedEvent(
            event: .open(caller: caller, surface: surface, destination: destination, anchor: place.anchor, focus: place.focus),
            opened: ShellOpenedFrame(route: ShellKeys.route(route), title: title)))
        return view.top.id != before && view.top.surface == surface
    }

    /// Moves within a series (open or change season, go up to the parent, replace a
    /// sibling episode) under the shared policy. Returns whether the view changed.
    @discardableResult
    public func seriesNavigate(_ series: ItemKey, selection: SeriesSelection, action: SeriesNavigation,
                               caller: CallerToken? = nil, route: String? = nil) -> Bool {
        let caller = caller ?? view.caller
        guard caller == view.caller, series.kind == .series, series.shellKeysAreValid, selection.shellKeysAreValid,
              permits(.detail(item: series)) else { return false }
        let before = revision
        enqueue(ShellQueuedEvent(
            event: .seriesNavigate(caller: caller, series: series, selection: selection, action: action),
            opened: ShellOpenedFrame(route: ShellKeys.route(route), title: nil)))
        return revision != before
    }

    /// The user pressed Back: the header's Back is `.explicit`, the leading-edge
    /// swipe `.system`. Rust applies the shared Back policy (D14); close host layers
    /// first, or describe them in `context`.
    public func back(_ source: BackSource, context: BackContext = BackContext(diagnostics: false, recovery: false)) {
        let place = view.playback == nil ? leavingPlace(for: view.caller) : ShellLeavingPlace.nowhere
        apply(.back(source: source, context: context, anchor: place.anchor, focus: place.focus))
    }

    /// What Back from `source` would do now (Rust's `back_action`).
    public func backAction(_ source: BackSource,
                           context: BackContext = BackContext(diagnostics: false, recovery: false)) -> BackAction {
        shellBackPolicy(source: source, context: context, view: view)
    }

    /// Home's root, as the player asks for after it stopped.
    public func home() {
        let place = view.playback == nil ? leavingPlace(for: view.caller) : ShellLeavingPlace.nowhere
        apply(.home(anchor: place.anchor, focus: place.focus))
    }

    /// Playback was admitted from the frame `caller` names (D15), before the player
    /// is installed: the open playback layer, or nil when the frame is no longer on top.
    @discardableResult
    public func playStarted(caller: CallerToken? = nil) -> OpId? {
        let caller = caller ?? view.caller
        guard caller == view.caller else { return nil }
        let place = leavingPlace(for: caller)
        apply(.playStarted(caller: caller, anchor: place.anchor, focus: place.focus))
        return view.playback
    }

    /// The playback layer `op` ended; an end of a layer that is no longer open is dropped.
    public func playbackEnded(_ op: OpId) {
        apply(.playbackEnded(op: op))
    }

    /// The surface `frame` showed ended on its own; Back skips it.
    public func expire(_ frame: FrameId) {
        apply(.expire(frame: frame))
    }

    /// Whether an action taken under `token` still acts on the frame on top, with nothing playing.
    public func isCurrent(_ token: CallerToken) -> Bool {
        view.caller == token && view.playback == nil
    }

    // MARK: Per-frame host state

    /// Records where the frame `caller` names is scrolled; it crosses to Rust only
    /// inside the next discrete event (an open, a destination change, Back, Play or
    /// a state save), never per scroll frame (I6).
    public func noteAnchor(_ anchor: ViewportAnchor?, focus: String? = nil, for caller: CallerToken) {
        guard caller == view.caller else { return }
        leaving = ShellLeavingPlace(caller: caller, anchor: anchor, focus: focus)
    }

    /// The anchor a returning frame left with, once; nil for a fresh visit.
    public func takeAnchor(for frame: FrameId) -> ViewportAnchor? {
        anchors.remove(frame)
    }

    /// The focus key a returning frame left with, once.
    public func takeFocus(for frame: FrameId) -> String? {
        focuses.remove(frame)
    }

    /// The host route `frame` was opened with, also after a restore.
    public func route(of frame: NavFrame?) -> String? {
        frame.flatMap { routes[$0.id] }
    }

    /// The title `frame` was opened with, in this process.
    public func title(of frame: NavFrame?) -> String? {
        frame.flatMap { titles[$0.id] }
    }

    // MARK: Envelope

    /// Changes the admitted envelope's slice-owned fields (a discrete change,
    /// bounded by Rust and stored at once). False while unbound or restoring.
    @discardableResult
    public func changeEnvelope(_ update: (inout ShellEnvelopeDraft) -> Void) -> Bool {
        guard let scope, view.restore == .idle, let current = envelopeStorage else { return false }
        var draft = ShellEnvelopeDraft(current)
        update(&draft)
        publish(draft.envelope(identity: scope.identity, frameRoutes: current.frameRoutes))
        return true
    }

    /// The latest viewport recorded for `key`.
    public func viewport(_ key: String) -> ShellViewport? {
        envelopeStorage?.viewports.last { $0.key == key }
    }

    /// Records a viewport (Android `recordViewport`): a new key is a discrete
    /// change; moving a recorded one is a scroll frame, written at the next state save.
    public func recordViewport(_ viewport: ShellViewport) {
        guard scope != nil, view.restore == .idle, let current = envelopeStorage,
              (1...8192).contains(viewport.key.utf8.count),
              viewport.itemId.map({ (1...2048).contains($0.utf8.count) }) ?? true,
              self.viewport(viewport.key) != viewport else { return }
        var draft = ShellEnvelopeDraft(current)
        draft.viewports = draft.viewports.filter { $0.key != viewport.key } + [viewport]
        publish(draft.envelope(identity: current.identity, frameRoutes: current.frameRoutes),
                scrollFrame: self.viewport(viewport.key) != nil)
    }

    // MARK: Stepping

    /// The shell's one step site for a raw event (corpus replays use it directly).
    /// Returns the step, or nil when it was queued behind running effects.
    @discardableResult
    func apply(_ event: NavEvent, now: Now? = nil) -> NavStep? {
        enqueue(ShellQueuedEvent(event: event, now: now))
    }

    @discardableResult
    private func enqueue(_ item: ShellQueuedEvent) -> NavStep? {
        guard !stepping else {
            queue.append(item)
            return nil
        }
        stepping = true
        defer { stepping = false }
        let step = run(item)
        while !queue.isEmpty {
            run(queue.removeFirst())
        }
        return step
    }

    @discardableResult
    private func run(_ item: ShellQueuedEvent) -> NavStep {
        let before = authority
        let wasResolving = view.restore == .resolving
        if case .bind(let next) = item.event { authority = next }
        let known = seen.keys
        let step = handle.step(event: item.event, now: item.now ?? clock.now())
        if revision != step.revision { revision = step.revision }
        if let published = step.view {
            if let opened = item.opened, !known.contains(published.top.id) || item.isSeriesNavigation {
                // The frame an open pushed keeps the host route it was opened with.
                if let route = opened.route { routes.set(published.top.id, route) }
                if let title = opened.title { titles.set(published.top.id, title) }
            }
            view = published
            remember(published)
        }
        if effects != step.effects { effects = step.effects }
        execute(step.effects, after: item.event, known: known, before: before)
        if wasResolving, view.restore == .idle, envelopeStorage == nil, !item.event.isEffectResult,
           let scope, scope.authority == authority {
            // The user navigated away from a stored stack still being read (Rust
            // abandoned it): the shell continues with the envelope that waited,
            // and the read's answer is no longer wanted.
            cancelRead()
            publishAbandoned(for: scope)
        }
        return step
    }

    /// Publishes the envelope a stored stack waited with (or a fresh one) once
    /// Rust is idle without having admitted it.
    private func publishAbandoned(for scope: ShellAccountScope) {
        // Preserve the user's search draft for this login. No route, library
        // selection or anchor is admitted from an unfinished read.
        var draft = ShellEnvelopeDraft(ShellEnvelopeDraft.fresh(scope.identity))
        if let pendingEnvelope, pendingEnvelope.identity == scope.identity {
            draft.searchQuery = pendingEnvelope.searchQuery
            draft.searchResultTab = pendingEnvelope.searchResultTab
        }
        pendingEnvelope = nil
        publish(draft.envelope(identity: scope.identity, frameRoutes: []))
    }

    private func execute(_ effects: [NavEffect], after event: NavEvent, known: Set<FrameId>, before: Authority?) {
        let admitting = event.isEffectResult
        for effect in effects {
            switch effect {
            case .restore(let frame, let anchor, let focus):
                // A fresh root visit keeps the slice's own memory; any other frame
                // carrying an anchor is returning, also one admitted by a restore.
                let returning = known.contains(frame) || admitting || view.top.surface != .root
                if returning, let anchor { anchors.set(frame, anchor) } else { anchors.remove(frame) }
                if returning, let focus { focuses.set(frame, focus) } else { focuses.remove(frame) }
                if frame == view.top.id { restores += 1 }
            case .stopPlayback(let op):
                playback?.stopPlayback(op)
            case .closeDiagnostics, .exitApp:
                break
            case .resolveRestore(let op, _, let items, let collections):
                resolve(op: op, items: items, collections: collections)
            case .persist(let slot, let bytes):
                guard slot == Self.navigationStoreSlot, !preservingNavigation else { continue }
                storedFrames = bytes.isEmpty ? [] : navigationStoredFrames(bytes: bytes)
                // Signing out clears what was stored for the account just unbound.
                guard let owner = (authority ?? before).map(Self.storeScope) else { continue }
                if bytes.isEmpty {
                    clear(owner)
                } else {
                    store?.write(bytes, slot: .navigation, scope: owner)
                    if let scope, owner == scope.storeScope {
                        store?.write(scope.navigationBinding(bytes), slot: .navigationBinding, scope: owner)
                    }
                    saveEnvelope()
                }
            }
        }
    }

    // MARK: Restore reads

    private func resolve(op: OpId, items: [ItemKey], collections: [CollectionKey]) {
        cancelRead()
        // Without a reader (corpus replays) the effect is recorded, not answered.
        guard let reader, let scope else { return }
        let candidate = view.restore == .resolving
        let request = ShellRestoreRequest(scope: scope, items: items, collections: collections,
                                          envelope: candidate ? pendingEnvelope : envelopeStorage)
        readTask = Task { [weak self, reader] in
            let read = await reader.read(request)
            guard let self, !Task.isCancelled, self.scope == scope else { return }
            self.readTask = nil
            self.answer(op: op, read: read, candidate: candidate)
        }
    }

    /// One `Effect` step answers the read (Rust drops it unless still awaited, I2);
    /// an admitted stack brings its envelope.
    private func answer(op: OpId, read: ShellRestoreRead?, candidate: Bool) {
        let result: NavResult = if let read {
            .resolved(missingItems: read.missingItems, missingCollections: read.missingCollections)
        } else {
            .failed
        }
        apply(.effect(op: op, result: result))
        guard candidate, let scope else { return }
        switch view.restore {
        case .idle:
            // A stack the user already left published its envelope then and left
            // nothing waiting: Rust dropped this answer, and the shell's envelope
            // since then stays. A placeholder published while the reads failed is
            // replaced by the stored envelope now admitted.
            guard pendingEnvelope != nil || envelopeStorage == nil else { break }
            let admitted = read?.envelope.flatMap { $0.identity == scope.identity ? $0 : nil }
            for route in admitted?.frameRoutes ?? [] where storedFrames.contains(route.frame) {
                routes.set(route.frame, route.route)
            }
            pendingEnvelope = nil
            publish(admitted ?? ShellEnvelopeDraft.fresh(scope.identity), admits: true)
        case .failed:
            // Home stays usable; the stored stack and its envelope wait for Retry.
            if envelopeStorage == nil { publish(ShellEnvelopeDraft.fresh(scope.identity)) }
        case .resolving:
            break
        }
    }

    private func cancelRead() {
        readTask?.cancel()
        readTask = nil
    }

    /// Waits for the restore reads in flight, including reads they lead to.
    func settle() async {
        while let task = readTask {
            await task.value
            if readTask == task { readTask = nil }
        }
    }

    // MARK: Storage

    /// `admits` marks a stored envelope admitted over a placeholder (after
    /// Retry): slices adopt it as they adopt a first one.
    private func publish(_ value: ShellEnvelope, scrollFrame: Bool = false, admits: Bool = false) {
        let admitting = envelopeStorage == nil || admits
        envelopeStorage = scrollFrame ? value : shellEnvelopeBounded(envelope: value)
        if scrollFrame {
            envelopeUnsaved = true
        } else {
            envelopeRevision += 1
            saveEnvelope()
        }
        if admitting, let admitted = envelopeStorage { onAdmit?(admitted) }
    }

    private func setEnvelope(_ value: ShellEnvelope?) {
        pendingEnvelope = nil
        envelopeStorage = value
        envelopeUnsaved = false
        envelopeRevision += 1
    }

    /// Writes the admitted envelope with the stored frames' routes. Nothing is
    /// written while a stored stack waits (Rust stores no stack then either).
    private func saveEnvelope() {
        envelopeUnsaved = true
        guard let scope, scope.storesState, view.restore == .idle, let current = envelopeStorage,
              let store else { return }
        let frameRoutes = storedFrames.compactMap { frame in
            routes[frame].map { ShellFrameRoute(frame: frame, route: $0) }
        }
        let routed = ShellEnvelopeDraft(current).envelope(identity: current.identity, frameRoutes: frameRoutes)
        guard let bytes = shellEnvelopeEncode(envelope: routed) else { return }
        store.write(bytes, slot: .envelope, scope: scope.storeScope)
        envelopeUnsaved = false
    }

    private func clear(_ owner: ShellStoreScope) {
        store?.write(nil, slot: .navigation, scope: owner)
        store?.write(nil, slot: .navigationBinding, scope: owner)
        store?.write(nil, slot: .envelope, scope: owner)
    }

    // MARK: Helpers

    private func remember(_ view: NavView) {
        seen.set(view.top.id, true)
        if let below = view.below { seen.set(below.id, true) }
    }

    private func leavingPlace(for caller: CallerToken) -> ShellLeavingPlace {
        guard let leaving, leaving.caller == caller else { return .nowhere }
        return leaving
    }

    /// While bound, a detail whose library is known must be one the account may see
    /// (Android `admits`); Rust drops such frames only at the next `Permitted`.
    private func permits(_ surface: Surface) -> Bool {
        guard let scope, case .detail(let item) = surface, let library = item.library else { return true }
        return scope.permittedLibraries.contains(library.lowercased())
    }

    private static func storeScope(_ authority: Authority) -> ShellStoreScope {
        ShellStoreScope(server: authority.server, account: authority.account)
    }
}

/// Rust's Back policy for the phone, outside the model so the exported
/// `backAction` is not shadowed by the model's method of the same name.
private func shellBackPolicy(source: BackSource, context: BackContext, view: NavView) -> BackAction {
    backAction(form: .phone, source: source, context: context, playback: view.playback != nil,
               depth: view.depth, destination: view.destination)
}

/// The anchor and focus the frame on top was left with.
struct ShellLeavingPlace {
    let caller: CallerToken?
    let anchor: ViewportAnchor?
    let focus: String?

    static let nowhere = ShellLeavingPlace(caller: nil, anchor: nil, focus: nil)
}

/// The host route and title of the frame an open is about to push.
struct ShellOpenedFrame {
    let route: String?
    let title: String?
}

struct ShellQueuedEvent {
    let event: NavEvent
    var now: Now?
    var opened: ShellOpenedFrame?

    init(event: NavEvent, now: Now? = nil, opened: ShellOpenedFrame? = nil) {
        self.event = event
        self.now = now
        self.opened = opened
    }

    var isSeriesNavigation: Bool {
        if case .seriesNavigate = event { return true }
        return false
    }
}

extension NavEvent {
    var isEffectResult: Bool {
        if case .effect = self { return true }
        return false
    }
}

/// Host state kept per frame, newest last, bounded like Android's (the live stack
/// bound, twice).
struct ShellFrameMemory<Value> {
    static var limit: Int { 128 }

    private var order: [FrameId] = []
    private var values: [FrameId: Value] = [:]

    subscript(frame: FrameId) -> Value? { values[frame] }

    var keys: Set<FrameId> { Set(values.keys) }

    mutating func set(_ frame: FrameId, _ value: Value) {
        if values.updateValue(value, forKey: frame) != nil {
            order.removeAll { $0 == frame }
        }
        order.append(frame)
        while order.count > Self.limit {
            values[order.removeFirst()] = nil
        }
    }

    @discardableResult
    mutating func remove(_ frame: FrameId) -> Value? {
        guard let value = values.removeValue(forKey: frame) else { return nil }
        order.removeAll { $0 == frame }
        return value
    }
}
