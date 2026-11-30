import AVFoundation

/// The desktop client's interface sounds. They follow the silent switch and mix with other audio,
/// VoiceOver included.
enum Sound: String, Sendable {
	case paired = "authsuccess"
	case newEntry = "clipsync"
	case connected
	case deleted = "delete"

	/// Returns at once. Starting audio can block for seconds, which on the main thread would
	/// freeze the screen and VoiceOver with it.
	func play() {
		SoundPlayers.shared.play(self)
	}
}

/// `@unchecked` covers the players, which are only touched on `queue`.
private final class SoundPlayers: @unchecked Sendable {
	static let shared = SoundPlayers()

	private let queue = DispatchQueue(label: "com.ims-productions.airclip.sound", qos: .userInitiated)
	/// A player has to be kept while it plays.
	private var players: [Sound: AVAudioPlayer] = [:]

	func play(_ sound: Sound) {
		queue.async { [self] in
			do {
				try AVAudioSession.sharedInstance().setCategory(.ambient)
				if players[sound] == nil, let url = Bundle.main.url(forResource: sound.rawValue, withExtension: "mp3") {
					players[sound] = try AVAudioPlayer(contentsOf: url)
				}
				players[sound]?.play()
			} catch {
				NSLog("Could not play a sound: %@", error.localizedDescription)
			}
		}
	}
}
