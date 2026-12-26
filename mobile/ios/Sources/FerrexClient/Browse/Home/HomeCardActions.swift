import FerrexPresentationCore

/// Actions belong to the displayed occurrence. Read the current answer at
/// tap time, including the binding and the action behind a series card.
@MainActor
struct HomeCardActions {
    let row: String
    let store: BrowseStore
    let model: HomeFeedModel
    let navigator: any BrowseNavigator

    func open(_ card: HomeCard) -> (@MainActor () -> Void)? {
        guard card.open != nil || card.availability == .retryable else { return nil }
        let revision = model.readRevision
        let caller = navigator.caller
        return {
            guard model.readRevision == revision, navigator.caller == caller else { return }
            if card.availability == .retryable {
                model.retryDetails(row: row, card: card.key, target: card.target)
                return
            }
            guard let route = model.route(row: row, card: card.key), route == card.open else { return }
            navigator.openDetail(route, title: card.title, caller: caller, leaving: store.anchor(for: .home))
        }
    }

    func connections(_ card: HomeCard) -> @MainActor () -> Bool {
        let caller = navigator.caller
        let revision = model.readRevision
        return {
            guard navigator.caller == caller, model.readRevision == revision, let route = card.open else { return false }
            return model.route(row: row, card: card.key) == route
        }
    }

    func play(_ card: HomeCard) -> (@MainActor () -> Void)? {
        guard let launcher = store.playback, let action = card.play else { return nil }
        let revision = model.readRevision
        let caller = navigator.caller
        return {
            guard model.readRevision == revision, navigator.caller == caller,
                  let request = model.playRequest(row: row, card: card.key),
                  request.route == action.target.route, request.hint == action.hint else { return }
            Task {
                guard model.readRevision == revision, navigator.caller == caller,
                      model.playRequest(row: row, card: card.key) == request else { return }
                await launcher.play(request, caller: caller)
            }
        }
    }
}
