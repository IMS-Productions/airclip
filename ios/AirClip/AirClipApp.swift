import SwiftUI

@main
struct AirClipApp: App {
	@State private var model = AppModel()
	@Environment(\.scenePhase) private var scenePhase

	var body: some Scene {
		WindowGroup {
			RootView(model: model)
				.task { await model.launch() }
				.onChange(of: scenePhase) { _, phase in
					model.setForeground(phase != .background)
				}
		}
	}
}

private struct RootView: View {
	let model: AppModel

	var body: some View {
		switch model.screen {
		case .opening:
			ProgressView("Opening history…")
		case .setup:
			FirstSetup(app: model)
		case .history:
			HistoryView(model: model)
		case .failed(let message):
			Form {
				ErrorRow(message: message)
				Button("Try again") {
					Task { await model.launch() }
				}
				Button("Set up again") {
					model.setUpAgain()
				}
			}
		}
	}
}

private struct FirstSetup: View {
	@State private var model: SetupModel

	init(app: AppModel) {
		_model = State(initialValue: SetupModel(app: app))
	}

	var body: some View {
		SetupView(model: model)
	}
}
