import SwiftUI

/// What a `StatsTable` cell draws, as plain comparable values.
///
/// A column that returns these (rather than an `AnyView`) lets the table draw
/// each row as an `Equatable` view: SwiftUI skips a row whose cells, striping
/// and selection are unchanged, and the cells are concrete views it can diff.
enum StatsCellContent: Equatable {
    /// A number or short text, `NumberCell`.
    case number(String, dimmed: Bool = false, help: String? = nil)
    /// A duration (or count) with its bar, `BarCell`. `nil` draws a dash.
    case bar(Double?, full: TimeInterval, format: BarFormat = .duration, help: String? = nil)
    /// Open PRs waiting on someone's review, `WaitingCell`.
    case waiting(pending: Int, oldestSince: Date?)
    /// A person's avatar and name, with a warning mark when `needsAttention`.
    case person(avatar: URL?, name: String, needsAttention: Bool)
    /// One line of text in one of a few shared looks.
    case text(String, style: TextStyle = .plain, help: String? = nil)
    /// How many runs or jobs fell in each duration bucket, `HistogramCell`.
    case histogram([Int])
    /// A value per week as small bars, oldest first, `SparkBars`.
    case sparkBars([Double], help: String)
    /// A value per week as a line, with gaps where there's none, `SparkLine`.
    case sparkLine([Double?], help: String)
    /// A run of outcomes, newest first, drawn oldest first as ticks, `OutcomeTicks`.
    case outcomes([RunOutcome])
    /// The default branch's state: red, green, or `nil` for no runs. Drawn
    /// with a word as well as a colour, `BranchBadge`.
    case branch(isRed: Bool?, help: String)
    /// A figure with its change on the period before, `ChangeLabel`. Pass
    /// `nil` where there's no period to compare with.
    case change(String, StatChange?)
    /// A name with a smaller grey detail after it.
    case pair(String, secondary: String)
    /// A name with an icon after it when `mark` is set. `help` is the whole
    /// cell's tooltip.
    case marked(String, mark: Mark?, help: String? = nil)
    /// A title with a smaller grey line under it, which is left out when
    /// `detail` is nil.
    case twoLine(String, detail: String?, titleStyle: TextStyle = .plain)

    /// An icon after a name, with what it means as its tooltip and its
    /// accessibility label.
    struct Mark: Equatable {
        let symbol: String
        let tone: Tone
        let help: String

        enum Tone: Equatable {
            case critical
            case secondary
        }
    }

    enum BarFormat: Equatable {
        case duration
        case count
    }

    enum TextStyle: Equatable {
        case plain
        /// Medium weight, for a row's name.
        case emphasised
        /// Monospaced digits, so figures line up down a column.
        case digits
        case secondary
    }
}

/// One column's share of a row's layout, comparable so a row can be too.
struct StatsColumnLayout: Equatable {
    let id: String
    let width: CGFloat?
    let minWidth: CGFloat
    let alignment: Alignment
    /// A gutter is drawn before this column.
    let startsGroup: Bool
}

/// A table row whose cells are `StatsCellContent`. Marked `.equatable()` by
/// `StatsTable`; the closures are left out of `==`, so they must not read
/// anything that changes the row's look without changing its cells.
struct StatsCellRow: View, Equatable {
    let layout: [StatsColumnLayout]
    let cells: [StatsCellContent]
    let striped: Bool
    let isSelected: Bool
    let rowHeight: CGFloat
    let cellPadding: CGFloat
    let sortSlot: CGFloat
    let groupGap: CGFloat
    let onSelect: () -> Void
    /// Built only when the menu opens.
    let menu: () -> AnyView

    static func == (lhs: StatsCellRow, rhs: StatsCellRow) -> Bool {
        lhs.layout == rhs.layout && lhs.cells == rhs.cells
            && lhs.striped == rhs.striped && lhs.isSelected == rhs.isSelected
    }

    var body: some View {
        Button(action: onSelect) {
            HStack(spacing: 0) {
                ForEach(Array(layout.enumerated()), id: \.element.id) { index, column in
                    if column.startsGroup { gutter }
                    sized(column) {
                        // Color.clear keeps the column's width when a cell
                        // draws nothing.
                        ZStack(alignment: column.alignment) {
                            Color.clear
                            StatsCellView(content: cells[index])
                                .padding(.horizontal, cellPadding)
                        }
                    }
                }
            }
            .frame(height: rowHeight)
            .background(
                isSelected
                    ? AnyShapeStyle(Color.accentColor.opacity(0.22))
                    : striped ? AnyShapeStyle(.quaternary.opacity(0.35)) : AnyShapeStyle(.clear),
                in: RoundedRectangle(cornerRadius: 6)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .contextMenu { menu() }
    }

    /// Frames a cell to its column. Same framing as `StatsTable.sized`.
    @ViewBuilder
    private func sized<Content: View>(_ column: StatsColumnLayout, @ViewBuilder _ content: () -> Content) -> some View {
        if let fixed = column.width.map({ $0 + sortSlot }) {
            // Clipped, so a cell too wide for its column can't push the
            // columns after it along.
            content().frame(width: fixed, alignment: column.alignment).clipped()
        } else {
            content().frame(minWidth: column.minWidth, maxWidth: .infinity, alignment: column.alignment)
        }
    }

    private var gutter: some View {
        Rectangle()
            .fill(Color.separatorLine)
            .frame(width: 1)
            .frame(width: groupGap)
            .frame(maxHeight: .infinity)
    }
}

/// Draws one `StatsCellContent` with the shared cell views.
struct StatsCellView: View {
    let content: StatsCellContent

    var body: some View {
        switch content {
        case .number(let text, let dimmed, let help):
            NumberCell(text: text, dimmed: dimmed).help(help ?? "")
        case .bar(let value, let full, let format, let help):
            BarCell(value: value, scale: BarScale(full: full), format: format == .count ? { Int($0).formatted() } : { $0.compactDuration })
                .help(help ?? "")
        case .waiting(let pending, let oldestSince):
            WaitingCell(pending: pending, oldestSince: oldestSince)
        case .text(let text, let style, let help):
            Self.styled(text, style).lineLimit(1)
                .help(help ?? "")
        case .histogram(let counts):
            HistogramCell(counts: counts)
        case .sparkBars(let values, let help):
            SparkBars(values: values, help: help)
        case .sparkLine(let values, let help):
            SparkLine(values: values, help: help)
        case .outcomes(let outcomes):
            OutcomeTicks(outcomes: outcomes)
        case .branch(let isRed, let help):
            BranchBadge(isRed: isRed, help: help)
        case .change(let text, let change):
            HStack(spacing: 6) {
                Text(text).monospacedDigit()
                ChangeLabel(change: change).font(.caption)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        case .pair(let name, let secondary):
            HStack(spacing: 6) {
                Text(name).lineLimit(1)
                Text(secondary).foregroundStyle(.secondary).lineLimit(1)
            }
        case .marked(let text, let mark, let help):
            HStack(spacing: 6) {
                Text(text).lineLimit(1)
                if let mark {
                    Image(systemName: mark.symbol)
                        .foregroundStyle(mark.tone.color)
                        .help(mark.help)
                        .accessibilityLabel(mark.help)
                }
            }
            .help(help ?? "")
        case .twoLine(let title, let detail, let titleStyle):
            VStack(alignment: .leading, spacing: 2) {
                Self.styled(title, titleStyle).lineLimit(1)
                if let detail {
                    Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
        case .person(let avatar, let name, let needsAttention):
            HStack(spacing: 8) {
                Avatar(url: avatar, size: 22)
                Text(name).lineLimit(1)
                if needsAttention {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                        .help("Answers under half their review requests, or takes over a day at the median")
                        .accessibilityLabel("Slow or unresponsive reviewer")
                }
            }
        }
    }

    /// `text` in one of the shared looks, still a `Text` so callers can
    /// limit its lines.
    private static func styled(_ text: String, _ style: StatsCellContent.TextStyle) -> Text {
        switch style {
        case .plain: Text(text)
        case .emphasised: Text(text).fontWeight(.medium)
        case .digits: Text(text).monospacedDigit()
        case .secondary: Text(text).foregroundStyle(.secondary)
        }
    }
}

extension StatsCellContent.Mark.Tone {
    var color: Color {
        switch self {
        case .critical: ChartPalette.critical
        case .secondary: .secondary
        }
    }
}
