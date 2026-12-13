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
