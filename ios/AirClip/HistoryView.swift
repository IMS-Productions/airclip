import SwiftUI

/// The sync status above the synced history. The status has its own space, so it stays in reach
/// however far the history is scrolled.
struct HistoryView: View {
	@Bindable var model: AppModel
	@State private var path: [String] = []
	@State private var showsCode = false
	@AccessibilityFocusState private var statusFocused: Bool

	var body: some View {
		NavigationStack(path: $path) {
			VStack(spacing: 0) {
				status
					// Otherwise the table takes half the height and large text is cut off.
					.layoutPriority(1)
				HistoryTable(
					entries: model.entries,
					emptyText: emptyText,
					entryToFocus: model.entryToFocus,
					open: { path = [$0] },
					perform: { model.perform($0, on: $1) },
					focused: { model.entryToFocus = nil }
				)
				.ignoresSafeArea(edges: .bottom)
			}
			.background(Color(.systemGroupedBackground))
			.navigationTitle("History")
			.navigationBarTitleDisplayMode(.inline)
			.navigationDestination(for: String.self) { id in
				EntryView(model: model, id: id)
			}
			.toolbar {
				ToolbarItem(placement: .primaryAction) {
					Button("Generate one-time code", systemImage: "number.square") {
						showsCode = true
					}
				}
			}
		}
		// On the stack, so that they also appear over an open entry.
		.alert("Delete this entry?", isPresented: isDeleting, presenting: model.deleting) { entry in
			Button("Delete", role: .destructive) {
				// Leave an open entry first, so it does not report its own deletion.
				path.removeAll { $0 == entry.id }
				Task { await model.delete(entry) }
			}
			Button("Cancel", role: .cancel) {}
		} message: { entry in
			Text("It is removed from history on all your devices.\n\n\(String((entry.name ?? entry.preview ?? "Locked").prefix(60)))")
		}
		.sheet(item: $model.prompt, onDismiss: { model.promptClosed(overList: path.isEmpty) }) { prompt in
			EntryPromptView(model: model, prompt: prompt)
		}
		.sheet(isPresented: $showsCode) {
			PairingCodeView(model: model)
		}
		.alert("airclip", isPresented: hasActionError, presenting: model.actionError) { _ in
			Button("OK", role: .cancel) {}
		} message: { error in
			Text(error)
		}
		.sheet(item: $model.pairingAgain) { setup in
			NavigationStack {
				PairView(model: setup)
					.toolbar {
						ToolbarItem(placement: .cancellationAction) {
							Button("Cancel") {
								model.pairingAgain = nil
							}
							.disabled(setup.working != nil)
						}
					}
			}
			.interactiveDismissDisabled(setup.working != nil)
			.task { await setup.connect() }
		}
		// Only after pairing; on relaunch the system chooses where focus starts.
		.task(id: model.pairings) {
			if model.pairings > 0 {
				statusFocused = true
			}
		}
		.onChange(of: model.outcome) { _, outcome in
			if outcome != nil {
				AccessibilityNotification.Announcement(statusText).post()
			}
		}
		.onChange(of: model.historyError) { _, error in
			if let error {
				AccessibilityNotification.Announcement("Error: \(error)").post()
			}
		}
	}

	private var isDeleting: Binding<Bool> {
		Binding(get: { model.deleting != nil }, set: { if !$0 { model.deleting = nil } })
	}

	private var hasActionError: Binding<Bool> {
		Binding(get: { model.actionError != nil }, set: { if !$0 { model.actionError = nil } })
	}

	private var status: some View {
		VStack(alignment: .leading, spacing: 8) {
			Label(statusText, systemImage: statusSymbol)
				// Ignores the icon, which would be read with a name of its own.
				.accessibilityElement(children: .ignore)
				.accessibilityLabel(statusText)
				.accessibilityFocused($statusFocused)
			if model.sync.needsPairing {
				Button("Pair again") {
					model.startPairingAgain()
				}
				.buttonStyle(.bordered)
			} else if case .failed = model.sync {
				Button("Try again") {
					model.retrySync()
				}
				.buttonStyle(.bordered)
			}
			if let error = model.historyError {
				// Found by a background check, so it must not take focus from the list.
				ErrorRow(message: error, takesFocus: false)
			}
			// The system's button, so iOS does not ask for permission each time.
			PasteButton(payloadType: String.self) { strings in
				Task { @MainActor in
					if let text = strings.first {
						await model.paste(text)
					}
				}
			}
			.accessibilityLabel("Paste clipboard")
		}
		.frame(maxWidth: .infinity, alignment: .leading)
		.padding()
	}

	private var statusText: String {
		switch model.sync {
		case .connecting: "Connecting to the server…"
		case .syncing: "Syncing…"
		case .connected: "Connected and synced"
		case .offline: "Offline. Showing saved history and retrying."
		case .unauthorized: "This device is no longer authorized. Pair again to sync."
		case .serverReplaced: "The server's history was replaced. Pair again to sync."
		case .stopped: "Sync is stopped"
		case .failed(let reason): "Sync stopped because of an error. \(reason)"
		}
	}

	private var statusSymbol: String {
		switch model.sync {
		case .connecting, .syncing: "arrow.triangle.2.circlepath"
		case .connected: "checkmark.circle"
		case .offline, .stopped: "wifi.slash"
		case .unauthorized, .serverReplaced, .failed: "exclamationmark.triangle"
		}
	}

	private var emptyText: String {
		switch model.sync {
		case .connecting, .syncing: "Loading history…"
		case .connected: "No history entries"
		default: "No history saved on this device"
		}
	}
}

extension Entry {
	/// When and where the entry was added, as far as that is known.
	var details: String? {
		let time = addedAt?.formatted(date: .abbreviated, time: .shortened)
		let origin = device ?? (local ? "this device" : nil)
		return switch (time, origin) {
		case let (time?, origin?): "Added \(time) on \(origin)"
		case let (time?, nil): "Added \(time)"
		case let (nil, origin?): "Added on \(origin)"
		case (nil, nil): nil
		}
	}
}

extension SetupModel: Identifiable {}
