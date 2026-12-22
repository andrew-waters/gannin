import SwiftUI
import Testing
@testable import Gannin

struct StatsCellRowTests {
    private let layout = [
        StatsColumnLayout(id: "a", width: nil, minWidth: 100, alignment: .leading, startsGroup: false),
        StatsColumnLayout(id: "b", width: 60, minWidth: 0, alignment: .leading, startsGroup: true),
    ]

    private func row(
        cells: [StatsCellContent] = [.number("1"), .bar(30, full: 60)],
        striped: Bool = false,
        isSelected: Bool = false,
        layout: [StatsColumnLayout]? = nil,
        onSelect: @escaping () -> Void = {}
    ) -> StatsCellRow {
        StatsCellRow(
            layout: layout ?? self.layout, cells: cells, striped: striped, isSelected: isSelected,
            rowHeight: 36, cellPadding: 10, sortSlot: 12, groupGap: 20,
            onSelect: onSelect, menu: { AnyView(EmptyView()) }
        )
    }

    @Test func equalWhenValuesMatchWhateverTheClosures() {
        var selected = 0
        #expect(row() == row(onSelect: { selected += 1 }))
        #expect(selected == 0)
    }

    @Test func differsWhenACellChanges() {
        #expect(row() != row(cells: [.number("2"), .bar(30, full: 60)]))
        #expect(row() != row(cells: [.number("1"), .bar(31, full: 60)]))
        #expect(row() != row(cells: [.number("1"), .bar(30, full: 60, format: .count)]))
        #expect(row() != row(cells: [.number("1", dimmed: true), .bar(30, full: 60)]))
    }

    @Test func textCellsDifferByStringAndStyle() {
        let base = row(cells: [.text("a"), .text("1", style: .digits)])
        #expect(base == row(cells: [.text("a"), .text("1", style: .digits)]))
        #expect(base != row(cells: [.text("b"), .text("1", style: .digits)]))
        #expect(base != row(cells: [.text("a", style: .secondary), .text("1", style: .digits)]))
        #expect(base != row(cells: [.text("a"), .text("1", style: .emphasised)]))
        #expect(base != row(cells: [.text("a", help: "tip"), .text("1", style: .digits)]))
    }

    @Test func chartCellsDifferByTheirValues() {
        let base = row(cells: [.histogram([1, 2, 0, 0, 0, 0]), .outcomes([.success, .failure])])
        #expect(base == row(cells: [.histogram([1, 2, 0, 0, 0, 0]), .outcomes([.success, .failure])]))
        #expect(base != row(cells: [.histogram([1, 3, 0, 0, 0, 0]), .outcomes([.success, .failure])]))
        #expect(base != row(cells: [.histogram([1, 2, 0, 0, 0, 0]), .outcomes([.failure, .success])]))
        #expect(row(cells: [.sparkBars([1, 2], help: "a"), .sparkLine([1, nil], help: "a")])
            != row(cells: [.sparkBars([1, 2], help: "b"), .sparkLine([1, nil], help: "a")]))
        #expect(row(cells: [.sparkBars([1, 2], help: "a"), .sparkLine([1, nil], help: "a")])
            != row(cells: [.sparkBars([1, 2], help: "a"), .sparkLine([1, 2], help: "a")]))
    }

    @Test func compositeCellsDifferByEachPart() {
        let change = StatChange(text: "+5%", isWorse: true)
        let mark = StatsCellContent.Mark(symbol: "xmark.circle.fill", tone: .critical, help: "1 workflow failing")
        let base = row(cells: [.change("3m", change), .marked("api", mark: mark, help: "acme/api")])
        #expect(base == row(cells: [.change("3m", change), .marked("api", mark: mark, help: "acme/api")]))
        #expect(base != row(cells: [.change("3m", nil), .marked("api", mark: mark, help: "acme/api")]))
        #expect(base != row(cells: [.change("3m", StatChange(text: "+5%", isWorse: false)), .marked("api", mark: mark, help: "acme/api")]))
        #expect(base != row(cells: [.change("3m", change), .marked("api", mark: nil, help: "acme/api")]))
        #expect(row(cells: [.pair("build", secondary: "linux"), .number("1")]) != row(cells: [.pair("build", secondary: "mac"), .number("1")]))
    }

    @Test func marksDifferByIconToneAndMeaning() {
        let mark = StatsCellContent.Mark(symbol: "laptopcomputer", tone: .secondary, help: "On this Mac")
        let base = row(cells: [.marked("@alex", mark: mark), .number("1")])
        #expect(base == row(cells: [.marked("@alex", mark: mark), .number("1")]))
        #expect(base != row(cells: [.marked("@alex", mark: .init(symbol: "xmark.circle.fill", tone: .secondary, help: "On this Mac")), .number("1")]))
        #expect(base != row(cells: [.marked("@alex", mark: .init(symbol: "laptopcomputer", tone: .critical, help: "On this Mac")), .number("1")]))
        #expect(base != row(cells: [.marked("@alex", mark: .init(symbol: "laptopcomputer", tone: .secondary, help: "Elsewhere")), .number("1")]))
    }

    @Test func twoLineCellsDifferByTitleDetailAndStyle() {
        let base = row(cells: [.twoLine("Fix it", detail: "acme/api#4"), .number("1")])
        #expect(base == row(cells: [.twoLine("Fix it", detail: "acme/api#4"), .number("1")]))
        #expect(base != row(cells: [.twoLine("Fix that", detail: "acme/api#4"), .number("1")]))
        #expect(base != row(cells: [.twoLine("Fix it", detail: "acme/api#5"), .number("1")]))
        #expect(base != row(cells: [.twoLine("Fix it", detail: nil), .number("1")]))
        #expect(base != row(cells: [.twoLine("Fix it", detail: "acme/api#4", titleStyle: .secondary), .number("1")]))
    }

    @Test func branchCellStatesAndTooltips() {
        #expect(StatsCellContent.branchHealth(nil) == .branch(isRed: nil, help: "No runs on the default branch outside PRs"))
        let red = BranchHealth(isRed: true, redSince: nil, recoveries: [], counts: OutcomeCounts(), recent: [])
        #expect(StatsCellContent.branchHealth(red) == .branch(isRed: true, help: "Failing on the default branch"))
        let green = BranchHealth(isRed: false, redSince: nil, recoveries: [60, 120], counts: OutcomeCounts(), recent: [])
        guard case .branch(let isRed, let help) = StatsCellContent.branchHealth(green) else {
            Issue.record("expected a branch cell")
            return
        }
        #expect(isRed == false)
        #expect(help.hasPrefix("Passing on the default branch. Back to green in a median "))
        #expect(help.hasSuffix("over 2 breakages in the window."))
    }

    @Test func differsWhenStripingOrSelectionChanges() {
        #expect(row() != row(striped: true))
        #expect(row() != row(isSelected: true))
    }

    @Test func differsWhenTheColumnsChange() {
        var narrower = layout
        narrower[1] = StatsColumnLayout(id: "b", width: 50, minWidth: 0, alignment: .leading, startsGroup: true)
        #expect(row() != row(layout: narrower))
    }

    @Test func barScaleKeepsItsFullWidth() {
        #expect(BarScale(full: 90).full == 90)
        #expect(BarScale(full: 90).fraction(45) == 0.5)
    }

    @Test func contentColumnsAreNotOpaqueViews() {
        let content = StatsColumn<Item>(id: "n", title: "N", help: "", width: 40, sortKey: { .number(Double($0.n)) }, content: { .number("\($0.n)") })
        let view = StatsColumn<Item>(id: "v", title: "V", help: "", width: 40, sortKey: { .number(Double($0.n)) }, cell: { _ in AnyView(EmptyView()) })
        if case .content = content.cell {} else { Issue.record("a content column should store values") }
        if case .view = view.cell {} else { Issue.record("a cell: column should keep its view") }
    }

    private struct Item: Identifiable {
        let n: Int
        var id: Int { n }
    }
}
