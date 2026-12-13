import FerrexPresentationCore

extension BrowseStore: ShellMenuSource {
    public func menuActions(for view: NavView) -> [ShellMenuAction] {
        guard view.destination == .libraries, view.top.surface == .root,
              let source = library.currentPage?.saveSource, !library.controls.draftDiffers,
              let features, features.canSaveCollections, features.session == source.session else { return [] }
        return [ShellMenuAction(id: "save-query", title: "Save collection", symbol: "square.stack.badge.plus") { [weak self] in
            guard let self, let features = self.features,
                  self.library.currentPage?.saveSource == source, !self.library.controls.draftDiffers,
                  features.session == source.session else { return }
            features.saveTarget = CollectionSaveTarget(session: source.session, intent: .query(source))
        }]
    }
}

extension LiveFeatureData: DetailSaving {
    var canSave: Bool { canSaveCollections }

    func openSave(for item: ItemKey, title: String) {
        guard let session, canSaveCollections, item.shellKeysAreValid else { return }
        saveTarget = CollectionSaveTarget(session: session, intent: .add(item))
    }
}
