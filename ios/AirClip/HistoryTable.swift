import SwiftUI
import UIKit

/// The entries, newest first. This is a table view rather than a SwiftUI `List` because a `List`
/// moves the rows being read when sync inserts or removes rows above them.
///
/// Every row has the same height. With self-sizing rows the table only estimates the ones that
/// have not been on screen, so the position it holds jumps once their real heights are known.
struct HistoryTable: UIViewRepresentable {
	let entries: [Entry]
	/// Shown as the only row when there are no entries.
	let emptyText: String
	/// A row to give VoiceOver focus, once, after a deletion or a closed form.
	let entryToFocus: String?
	let open: (String) -> Void
	let perform: (EntryAction, Entry) -> Void
	let focused: () -> Void
	/// Read so that a change of text size updates the table.
	@Environment(\.dynamicTypeSize) private var textSize

	/// Entry IDs are UUIDs, so this cannot collide with one.
	private static let emptyRow = ""
	private static let reuse = "entry"

	@MainActor
	final class Coordinator: NSObject, UITableViewDelegate {
		var entries: [String: Entry] = [:]
		var emptyText = ""
		var open: (String) -> Void = { _ in }
		var perform: (EntryAction, Entry) -> Void = { _, _ in }
		var rows: UITableViewDiffableDataSource<Int, String>?

		func tableView(_ tableView: UITableView, willSelectRowAt indexPath: IndexPath) -> IndexPath? {
			rows?.itemIdentifier(for: indexPath) == HistoryTable.emptyRow ? nil : indexPath
		}

		/// The long-press menu. Not swipe actions, which would list every action twice in
		/// VoiceOver beside the row's own.
		func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
			guard let id = rows?.itemIdentifier(for: indexPath), let entry = entries[id] else { return nil }
			return UIContextMenuConfiguration(actionProvider: { [weak self] _ in
				UIMenu(children: EntryAction.available(for: entry).map { action in
					UIAction(title: action.title, image: UIImage(systemName: action.symbol), attributes: action == .delete ? .destructive : []) { _ in
						self?.perform(action, entry)
					}
				})
			})
		}

		func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
			tableView.deselectRow(at: indexPath, animated: true)
			if let id = rows?.itemIdentifier(for: indexPath) {
				open(id)
			}
		}
	}

	func makeCoordinator() -> Coordinator {
		Coordinator()
	}

	func makeUIView(context: Context) -> UITableView {
		let table = UITableView(frame: .zero, style: .insetGrouped)
		table.register(UITableViewCell.self, forCellReuseIdentifier: Self.reuse)
		let coordinator = context.coordinator
		coordinator.rows = UITableViewDiffableDataSource(tableView: table) { [weak coordinator] table, indexPath, id in
			let cell = table.dequeueReusableCell(withIdentifier: Self.reuse, for: indexPath)
			let entry = coordinator?.entries[id]
			Self.configure(cell, entry: entry, emptyText: coordinator?.emptyText ?? "")
			cell.accessibilityCustomActions = entry.map { entry in
				EntryAction.available(for: entry).map { action in
					UIAccessibilityCustomAction(name: action.title) { _ in
						coordinator?.perform(action, entry)
						return true
					}
				}
			}
			return cell
		}
		table.delegate = coordinator
		return table
	}

	func updateUIView(_ table: UITableView, context: Context) {
		let coordinator = context.coordinator
		coordinator.open = open
		coordinator.perform = perform
		guard let rows = coordinator.rows else { return }
		defer { focus(table, rows) }

		let height = Self.rowHeight()
		if table.rowHeight != height {
			table.rowHeight = height
			table.estimatedRowHeight = height
			table.reloadData()
		}

		let ids = entries.isEmpty ? [Self.emptyRow] : entries.map(\.id)
		let latest = Dictionary(uniqueKeysWithValues: entries.map { ($0.id, $0) })
		var changed = rows.snapshot().itemIdentifiers.filter { id in
			latest[id] != nil && latest[id] != coordinator.entries[id]
		}
		if entries.isEmpty && coordinator.emptyText != emptyText && rows.indexPath(for: Self.emptyRow) != nil {
			changed.append(Self.emptyRow)
		}
		coordinator.entries = latest
		coordinator.emptyText = emptyText
		if rows.snapshot().itemIdentifiers == ids && changed.isEmpty {
			return
		}

		// At the top, new entries should come into view. Further down, hold the first visible row
		// that survives exactly where it is.
		var anchor: (id: String, offset: CGFloat)?
		if table.contentOffset.y > -table.adjustedContentInset.top + 1 {
			let surviving = Set(ids)
			for indexPath in table.indexPathsForVisibleRows ?? [] {
				if let id = rows.itemIdentifier(for: indexPath), surviving.contains(id) {
					anchor = (id, table.rectForRow(at: indexPath).minY - table.contentOffset.y)
					break
				}
			}
		}

		var snapshot = NSDiffableDataSourceSnapshot<Int, String>()
		snapshot.appendSections([0])
		snapshot.appendItems(ids)
		snapshot.reconfigureItems(changed.filter { ids.contains($0) })
		rows.apply(snapshot, animatingDifferences: false)

		if let anchor, let indexPath = rows.indexPath(for: anchor.id) {
			table.layoutIfNeeded()
			table.contentOffset.y = table.rectForRow(at: indexPath).minY - anchor.offset
		}
	}

	private func focus(_ table: UITableView, _ rows: UITableViewDiffableDataSource<Int, String>) {
		guard let entryToFocus, let indexPath = rows.indexPath(for: entryToFocus) else { return }
		table.layoutIfNeeded()
		let cell = table.cellForRow(at: indexPath)
		let done = focused
		// After this update: state cannot change during it.
		Task { @MainActor in
			if let cell {
				UIAccessibility.post(notification: .layoutChanged, argument: cell)
			}
			done()
		}
	}

	private static var textFont: UIFont { .preferredFont(forTextStyle: .body) }
	private static var detailsFont: UIFont { .preferredFont(forTextStyle: .footnote) }

	/// The date and device need more lines at the largest text sizes.
	private static var detailsLines: Int {
		UIApplication.shared.preferredContentSizeCategory.isAccessibilityCategory ? 4 : 2
	}

	/// Room for two lines of text, the details, and a line's height of margins at the current text
	/// size. Worked out from the fonts, so it does not depend on what has been laid out.
	private static func rowHeight() -> CGFloat {
		ceil(3 * textFont.lineHeight + CGFloat(detailsLines) * detailsFont.lineHeight)
	}

	private static func configure(_ cell: UITableViewCell, entry: Entry?, emptyText: String) {
		var content = cell.defaultContentConfiguration()
		content.textProperties.font = textFont
		content.textProperties.numberOfLines = 2
		content.secondaryTextProperties.font = detailsFont
		content.secondaryTextProperties.numberOfLines = detailsLines
		content.secondaryTextProperties.color = .secondaryLabel
		if let entry {
			let preview = entry.preview ?? "Locked"
			content.text = entry.name.map { "\($0): \(preview)" } ?? preview
			content.secondaryText = entry.details
			content.image = entry.isLocked ? UIImage(systemName: "lock") : nil
			cell.accessoryType = .disclosureIndicator
			cell.accessibilityTraits = .button
		} else {
			content.text = emptyText
			content.textProperties.color = .secondaryLabel
			cell.accessoryType = .none
			cell.accessibilityTraits = .staticText
		}
		cell.contentConfiguration = content
		// One element with the whole text, whatever is cut off on screen, and without the icons.
		cell.isAccessibilityElement = true
		cell.accessibilityLabel = [content.text, content.secondaryText].compactMap { $0 }.joined(separator: ". ")
	}
}
