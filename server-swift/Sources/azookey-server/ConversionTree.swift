import Foundation
import KanaKanjiConverterModule

/// Scores are natural-log-like path values; a lower temperature sharpens the shares.
let treeSoftmaxTemperature: Double = 1.0
/// Alternatives kept per clause; the candidate window shows the first few.
let treeBranchLimit = 8

/// One clause of a candidate: its text, the reading it converts, and the dictionary data it uses.
struct TreeClauseSpan: Equatable {
    var text: String
    var rubyStart: Int
    var rubyCount: Int
    var dataRange: Range<Int>
}

/// Split candidate data into clauses exactly as the clause boundaries sent to the client.
func clauseSpans(_ data: [DicdataElement]) -> [TreeClauseSpan] {
    var spans: [TreeClauseSpan] = []
    var index = 0
    var ruby = 0
    while index < data.count {
        let clause = Candidate.makePrefixClauseCandidate(data: data[index...])
        guard !clause.data.isEmpty else { break }
        let count = clause.data.reduce(0) { $0 + $1.ruby.count }
        spans.append(TreeClauseSpan(text: clause.text, rubyStart: ruby, rubyCount: count,
            dataRange: index ..< index + clause.data.count))
        index += clause.data.count
        ruby += count
    }
    return spans
}

/// Temperature softmax of log scores as integer percentages. Non-finite scores get 0.
func softmaxPercentages(_ scores: [Double], temperature: Double = treeSoftmaxTemperature) -> [Int] {
    let finite = scores.filter(\.isFinite)
    guard let maximum = finite.max() else { return scores.map { _ in 0 } }
    let weights = scores.map { $0.isFinite ? exp(($0 - maximum) / max(temperature, 1e-6)) : 0 }
    let total = weights.reduce(0, +)
    return weights.map { Int(($0 / total * 100).rounded()) }
}

/// The text the draft gives to the reading `start..<end`, or nil when its words cross the span.
func draftText(_ data: [DicdataElement], start: Int, end: Int) -> String? {
    var text = ""
    var position = 0
    for element in data {
        let next = position + element.ruby.count
        defer { position = next }
        if next <= start || position >= end { continue }
        guard position >= start, next <= end else { return nil }
        text += element.word
    }
    return text
}

/// Build the tree for the candidate shown first, as JSON matching the `ConversionTree` message.
/// Without matching clause data it falls back to one node for the whole candidate.
func conversionTree(top: Candidate, text: String, count: Int, snapshot: ConversionTreeSnapshot?) -> [String: Any] {
    let spans = clauseSpans(top.data)
    guard !spans.isEmpty, spans.map(\.text).joined() == text, spans.reduce(0, { $0 + $1.rubyCount }) == count else {
        return ["clauses": [["text": text, "corresponding_count": count, "probability": -1,
            "zenzai_corrected": false, "high_confidence": false, "branches": [Any]()]]]
    }
    guard let snapshot else {
        return ["clauses": spans.map { span -> [String: Any] in
            ["text": span.text, "corresponding_count": span.rubyCount, "probability": -1,
             "zenzai_corrected": false, "high_confidence": false, "branches": [Any]()]
        }]
    }
    // Dictionary nodes refer to the converter's best path, so they apply only when it is shown.
    let aligned = snapshot.best.data.map { [$0.word, $0.ruby] } == top.data.map { [$0.word, $0.ruby] }
    let draft = snapshot.draftPaths.max { $0.value < $1.value }
    let pathSpans = (snapshot.paths + snapshot.draftPaths).map { ($0.value, clauseSpans($0.data)) }
    var textOffset = 0
    let clauses = spans.map { span -> [String: Any] in
        defer { textOffset += span.text.count }
        var pool: [String: Double] = [:]
        func add(_ text: String, _ score: Double) {
            guard !text.isEmpty else { return }
            pool[text] = max(pool[text] ?? -.infinity, score)
        }
        for (value, candidateSpans) in pathSpans {
            for other in candidateSpans where other.rubyStart == span.rubyStart && other.rubyCount == span.rubyCount {
                add(other.text, Double(value))
            }
        }
        if aligned {
            let data = top.data
            for node in snapshot.nodes where node.start == span.dataRange.lowerBound {
                let replaced: Range<Int>
                let alternative: String
                if node.end == span.dataRange.upperBound {
                    replaced = span.dataRange
                    alternative = node.word
                } else if node.end == node.start + 1 {
                    replaced = node.start ..< node.end
                    alternative = node.word + data[node.end ..< span.dataRange.upperBound].map(\.word).joined()
                } else {
                    continue
                }
                let removed = data[replaced].reduce(0) { $0 + Double($1.value()) }
                add(alternative, Double(snapshot.best.value) - removed + Double(node.value))
            }
        }
        if pool[span.text] == nil {
            add(span.text, pool.values.max() ?? 0)
        }
        let entries = pool.sorted { $0.value == $1.value ? $0.key < $1.key : $0.value > $1.value }
        let percentages = softmaxPercentages(entries.map(\.value))
        let probability = percentages[entries.firstIndex { $0.key == span.text }!]
        let alternatives = zip(entries, percentages).filter { $0.0.key != span.text }
        let branches = alternatives.prefix(treeBranchLimit).map { ["text": $0.0.key, "probability": $0.1] as [String: Any] }
        var corrected = false
        if aligned {
            if let draft {
                corrected = draftText(draft.data, start: span.rubyStart, end: span.rubyStart + span.rubyCount) != span.text
            } else {
                // Without a draft, the clause where Zenzai asked for a fix is the corrected one.
                let range = textOffset ..< textOffset + span.text.count
                corrected = snapshot.zenzaiFixPrefixes.contains { prefix in
                    !prefix.isEmpty && text.hasPrefix(prefix) && range.contains(prefix.count - 1)
                }
            }
        }
        let confident = !corrected && probability >= 90 && alternatives.allSatisfy { $0.1 < 10 }
        return ["text": span.text, "corresponding_count": span.rubyCount, "probability": probability,
                "zenzai_corrected": corrected, "high_confidence": confident, "branches": Array(branches)]
    }
    return ["clauses": clauses]
}

func conversionTreeJSON(top: Candidate, text: String, count: Int, snapshot: ConversionTreeSnapshot?) -> String {
    let data = try! JSONSerialization.data(withJSONObject: conversionTree(top: top, text: text, count: count, snapshot: snapshot))
    return String(decoding: data, as: UTF8.self)
}
