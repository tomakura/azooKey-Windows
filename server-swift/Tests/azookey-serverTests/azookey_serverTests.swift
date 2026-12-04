import Testing
import Foundation
import KanaKanjiConverterModule
@testable import azookey_server

/// Cover absent and blank paths, bounded UTF-8 input, invalid files, and disabled personalization.
@Test func personalizationCanBeEnabledBeforeSelectingAFile() throws {
    let enabled: [String: Any] = ["enable": true, "personalization": true]
    #expect(try personalizationText(enabled) == "")
    #expect(try personalizationText(enabled.merging(["personalization_path": "  \n"]) { _, new in new }) == "")
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".txt")
    try String(repeating: "猫", count: 5000).write(to: url, atomically: true, encoding: .utf8)
    defer { try? FileManager.default.removeItem(at: url) }
    #expect(try personalizationText(enabled.merging(["personalization_path": url.path]) { _, new in new }) == String(repeating: "猫", count: 4096))
    #expect(throws: (any Error).self) {
        try personalizationText(enabled.merging(["personalization_path": url.path + ".missing"]) { _, new in new })
    }
    #expect(try personalizationText(["enable": false, "personalization": true, "personalization_path": url.path + ".missing"]) == "")
}

/// CRLF, LF, and CR resources must produce the same English words and exclude comments.
@Test func englishDictionaryAcceptsWindowsLineEndings() {
    for newline in ["\n", "\r\n", "\r"] {
        let source = ["# SCOWL", "windows", "meeting", "", "ab", "python"].joined(separator: newline)
        #expect(MixedInput.parseWords(source) == ["windows", "meeting", "python"])
    }
}

@Test func explicitConversionCompletesFinalN() {
    for (raw, expected) in [
        ("kakunin", "かくにん"),
        ("nihon", "にほん"),
        ("kakuninn", "かくにん"),
        ("python", "python"),
        ("kyouhagoogledekensaku", "きょうはgoogleでけんさく"),
    ] {
        var text = ComposingText()
        MixedInput.update(&text, raw: raw, style: .roman2kana)
        MixedInput.finish(&text)
        MixedInput.finish(&text)
        #expect(text.convertTarget == expected, "\(raw): \(text.convertTarget)")
        #expect(MixedInput.raw(text) == raw)
    }
}

/// The client shrinks its own copy of the reading by surface count, so finishing must not
/// change the length even when a custom table maps the separator to more characters.
@Test func finishKeepsTheReadingLength() throws {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".tsv")
    defer { try? FileManager.default.removeItem(at: url) }
    try "n\tn\nka\tか\nn{composition-separator}\tんあ\n".write(to: url, atomically: true, encoding: .utf8)
    InputStyleManager.registerInputStyle(table: try InputStyleManager.loadTable(from: url), for: "finish-test")
    let style = InputStyle.mapped(id: .tableName("finish-test"))
    var text = ComposingText()
    text.insertAtCursorPosition("kan", inputStyle: style)
    var unguarded = text
    unguarded.insertAtCursorPosition([.init(piece: .compositionSeparator, inputStyle: style)])
    #expect(unguarded.convertTarget == "かんあ")
    MixedInput.finish(&text)
    #expect(text.convertTarget == "かn")
}

/// Long readings leave less room for context and skip Zenzai before overrunning its batch.
@Test func zenzaiContextFitsTheTokenBatch() {
    func lengths(_ reading: Int, right: Int = 0) -> [Int]? {
        zenzaiContextLengths(reading: String(repeating: "あ", count: reading),
            rightContext: String(repeating: "い", count: right)).map { [$0.left, $0.right] }
    }
    #expect(lengths(0) == [128, 0])
    #expect(lengths(128) == [128, 0])
    #expect(lengths(150) == [84, 0])
    #expect(lengths(192) == [0, 0])
    #expect(lengths(193) == nil)
    // Right context takes up to 40 characters before left context gets the rest.
    #expect(lengths(0, right: 10) == [128, 10])
    #expect(lengths(0, right: 100) == [128, 40])
    #expect(lengths(150, right: 100) == [44, 40])
    #expect(lengths(180, right: 100) == [0, 24])
}

@Test func mixedEnglishReading() {
    for (raw, expected) in [
        ("windows", "windows"),
        ("windowswotsukaimasu", "windowsをつかいます"),
        ("kyouhagoogledekensaku", "きょうはgoogleでけんさく"),
        ("ashitameetinggaaru", "あしたmeetingがある"),
        ("pythonnobug", "pythonのbug"),
        ("kyouhagithub", "きょうはgithub"),
        ("soshitegithub", "そしてgithub"),
        // Absent from SCOWL, so "phone" alone used to leave "い" before it.
        ("iphonewokaikaeta", "iphoneをかいかえた"),
        ("ipadnoapuri", "ipadのあぷり"),
        // A final single "n" waits for the next stroke, as in plain romaji input.
        ("opushon", "おぷしょn"),
        ("opusyon", "おぷしょn"),
        ("hashutsujo", "はしゅつじょ"),
        ("chatta", "ちゃった"),
        ("chippu", "ちっぷ"),
        ("robotto", "ろぼっと"),
        ("İgithub", "İgithub"),
        ("arigatougozaimasu", "ありがとうございます"),
        ("konnnichiha", "こんにちは"),
        ("nihongowobenkyoushiteimasu", "にほんごをべんきょうしています"),
        ("make", "まけ"),
        ("sushi", "すし"),
        ("kore", "これ"),
        ("kanji", "かんじ"),
        ("kandou", "かんどう"),
        ("kandannnatesuto", "かんだんなてすと"),
    ] {
        var text = ComposingText()
        var strokes = ""
        for character in raw {
            strokes.append(character)
            MixedInput.update(&text, raw: strokes, style: .roman2kana)
            #expect(MixedInput.raw(text) == strokes)
        }
        #expect(text.convertTarget == expected, "\(raw): \(text.convertTarget)")
        var snapshot = ComposingText()
        MixedInput.update(&snapshot, raw: raw, style: .roman2kana)
        #expect(snapshot.convertTarget == text.convertTarget)
    }
    for raw in [
        "soshite", "hajimemashite", "yoroshikuonegaishimasu", "otsukaresamadesu",
        "ashitahakaishaniikimasu", "shiryouwokakuninshiteimasu", "kaigiwokaishishimasu",
        "kinouhakouenniikimashita", "toukyounoshingou", "kantannasetumeidesu",
        "konngetunoyotei", "shinchokuwokakunin", "seiseki", "watashinoshigoto",
        "toriaezuyattemimasu", "desukutoppu", "pasokon", "sofutowea", "konnnichiwa",
    ] {
        var text = ComposingText()
        MixedInput.update(&text, raw: raw, style: .roman2kana)
        #expect(text.convertTarget == MixedInput.romanized(raw, style: .roman2kana).convertTarget, "\(raw): \(text.convertTarget)")
    }
    for raw in [
        String(repeating: "kyouhaiitenkidesu", count: 12),
        String(repeating: "kyouhaiitenkidesu", count: 3) + "githubwotsukaimasu",
        String(repeating: "pythonnobugwoshirabemasu", count: 8),
    ] {
        var typed = ComposingText()
        var strokes = ""
        for character in raw {
            strokes.append(character)
            MixedInput.update(&typed, raw: strokes, style: .roman2kana)
            var snapshot = ComposingText()
            snapshot.insertAtCursorPosition(MixedInput.elements(strokes, style: .roman2kana))
            #expect(typed.convertTarget == snapshot.convertTarget, "\(strokes)")
            #expect(MixedInput.raw(typed) == strokes)
        }
    }
    var text = ComposingText()
    MixedInput.update(&text, raw: "windowswotsukau", style: .roman2kana)
    text.prefixComplete(composingCount: .surfaceCount(7))
    #expect(text.convertTarget == "をつかう")
    #expect(MixedInput.raw(text) == "wotsukau")
    text.deleteBackwardFromCursorPosition(count: 1)
    MixedInput.update(&text, raw: MixedInput.raw(text) + "i", style: .roman2kana)
    #expect(text.convertTarget == "をつかい")
}

@Test func dictionaryPartOfSpeechAndRequestOptions() {
    let entries = parseUserDictionary("やまだ\t山田\t人名姓\nとうきょう\t東京\t地名\n")
    #expect(entries.count == 2)
    #expect(entries[0].ruby == "ヤマダ")
    #expect(entries[0].lcid == 1290)
    #expect(entries[1].lcid == 1293)
    config["learning"] = false
    config["prediction"] = false
    config["typo_correction"] = false
    config["dynamic_candidates"] = false
    config["enable"] = false
    let options = getOptions()
    #expect(options.learningType == .nothing)
    #expect(options.requireJapanesePrediction == .disabled)
    config["prediction"] = true
    #expect(getOptions().requireJapanesePrediction == .manualMix)
    #expect(options.typoCorrectionMode == .disabled)
    #expect(options.specialCandidateProviders.isEmpty)
    config["enable"] = true
    if case .off = getOptions(predictionOnly: true).zenzaiMode {} else {
        Issue.record("Typing predictions must not run Zenzai")
    }
    config["enable"] = false

    // The reading path must remain usable without creating or invoking a converter.
    func edit(_ text: String, _ operation: Int32 = 0, _ count: Int32 = 0) -> String {
        text.withCString { input in
            let pointer = edit_reading(input: input, operation: operation, count: count)
            defer { free_text(pointer) }
            return String(cString: pointer)
        }
    }
    #expect(edit("", 3) == "")
    for (input, expected) in zip(["W", "i", "n", "d", "o", "w", "s"], ["W", "Wi", "Win", "Wind", "Windo", "Window", "Windows"]) {
        #expect(edit(input) == expected)
    }
    #expect(edit("", 1) == "Window")
    #expect(edit("s") == "Windows")
    #expect(edit("", 3) == "")
    #expect(edit("kanji") == "かんじ")
    let original = get_reading_input()
    #expect(String(cString: original) == "kanji")
    free_text(original)
    #expect(edit("", 2, 2) == "じ")
    #expect(edit("", 3) == "")
}

/// Learning links consecutive commits only when the new input follows the committed text.
@Test func commitsLinkOnlyWhenInputContinuesCommittedText() {
    #expect(continuesCommittedText("昨日は会議で今日は", "今日は"))
    let long = "とても長い確定文字列は文脈の上限を超えても末尾で判定する"
    #expect(continuesCommittedText(String(long.suffix(20)), long))
    #expect(!continuesCommittedText("は", "今日は"))
    #expect(!continuesCommittedText("別の段落", "今日は"))
    #expect(!continuesCommittedText("", "今日は"))
    #expect(!continuesCommittedText("今日は", ""))
}

/// Shares stay within 0...100 for empty, single, tied, non-finite, and extreme scores.
@Test func treeSoftmaxHandlesBoundaries() {
    #expect(softmaxPercentages([]) == [])
    #expect(softmaxPercentages([-42]) == [100])
    #expect(softmaxPercentages([-3, -3]) == [50, 50])
    #expect(softmaxPercentages([0, -.infinity, .nan]) == [100, 0, 0])
    #expect(softmaxPercentages([-.infinity]) == [0])
    #expect(softmaxPercentages([1e30, -1e30]) == [100, 0])
    #expect(softmaxPercentages([0, -1]) == [73, 27])
    // A higher temperature flattens the same scores.
    #expect(softmaxPercentages([0, -1], temperature: 100) == [50, 50])
    for scores in [[0.0, -0.5, -1, -2, -8], [-200, -201, -199.5]] {
        let shares = softmaxPercentages(scores)
        #expect(shares.allSatisfy { (0 ... 100).contains($0) })
        #expect(abs(shares.reduce(0, +) - 100) <= scores.count)
    }
}

private func word(_ word: String, _ ruby: String, _ cid: CIDData, _ value: PValue) -> DicdataElement {
    DicdataElement(word: word, ruby: ruby, cid: cid.cid, mid: MIDData.一般.mid, value: value)
}

private func path(_ data: [DicdataElement], _ value: PValue) -> Candidate {
    Candidate(text: data.map(\.word).joined(), value: value,
        composingCount: .surfaceCount(data.reduce(0) { $0 + $1.ruby.count }), lastMid: MIDData.一般.mid, data: data)
}

private func treeClauses(_ tree: [String: Any]) -> [[String: Any]] {
    tree["clauses"] as! [[String: Any]]
}

/// Each clause collects alternatives for the same reading from N-best paths and dictionary
/// nodes, and Zenzai marks only the clause where it overrode the statistical draft.
@Test func treeBranchesFollowClausesAndZenzaiCorrections() {
    let today = word("今日", "キョウ", .一般名詞, -10)
    let wa = word("は", "ハ", .係助詞ハ, -2)
    let sunny = word("晴れ", "ハレ", .一般名詞, -8)
    let swollen = word("腫れ", "ハレ", .一般名詞, -8)
    let top = path([today, wa, sunny], -20)
    #expect(clauseSpans(top.data).map(\.text) == ["今日は", "晴れ"])
    #expect(clauseSpans(top.data).map(\.rubyCount) == [4, 2])
    let snapshot = ConversionTreeSnapshot(
        best: top,
        paths: [top, path([word("京", "キョウ", .一般名詞, -12), wa, sunny], -22), path([today, wa, swollen], -21)],
        draftPaths: [path([today, wa, swollen], -19)],
        nodes: [.init(start: 0, end: 1, word: "教", value: -13), .init(start: 2, end: 3, word: "張れ", value: -30)]
    )
    let clauses = treeClauses(conversionTree(top: top, text: "今日は晴れ", count: 6, snapshot: snapshot))
    #expect(clauses.map { $0["text"] as! String } == ["今日は", "晴れ"])
    #expect(clauses.map { $0["corresponding_count"] as! Int } == [4, 2])
    let first = clauses[0]
    #expect(first["zenzai_corrected"] as! Bool == false)
    let firstBranches = (first["branches"] as! [[String: Any]]).map { $0["text"] as! String }
    #expect(firstBranches == ["京は", "教は"])
    #expect(first["probability"] as! Int == 94)
    #expect(first["high_confidence"] as! Bool)
    // The draft preferred 腫れ, so 晴れ keeps its lower statistical share but is marked.
    let second = clauses[1]
    #expect(second["zenzai_corrected"] as! Bool)
    #expect(second["high_confidence"] as! Bool == false)
    #expect(second["probability"] as! Int == 27)
    let secondBranches = second["branches"] as! [[String: Any]]
    #expect(secondBranches.first?["text"] as? String == "腫れ")
    #expect(secondBranches.first?["probability"] as? Int == 73)
    #expect(secondBranches.contains { $0["text"] as? String == "張れ" })
}

/// Candidates without matching clause data, such as templates or registered words shown in
/// place of the converter's best path, become one node; without Zenzai nothing is corrected.
@Test func treeFallsBackToOneNodeAndIgnoresZenzaiWhenOff() {
    let top = path([word("今日", "キョウ", .一般名詞, -10)], -10)
    let single = treeClauses(conversionTree(top: top, text: "2026年12月4日", count: 3, snapshot: nil))
    #expect(single.count == 1)
    #expect(single[0]["text"] as? String == "2026年12月4日")
    #expect(single[0]["probability"] as? Int == -1)
    #expect((single[0]["branches"] as? [Any])?.isEmpty == true)
    let registered = path([DicdataElement(word: "検証専用語", ruby: "キョウ", cid: CIDData.固有名詞.cid,
        mid: MIDData.一般.mid, value: -5, metadata: .isFromUserDictionary)], -5)
    let snapshot = ConversionTreeSnapshot(
        best: top,
        paths: [top],
        draftPaths: [top],
        zenzaiFixPrefixes: ["検証専用語"],
        nodes: [.init(start: 0, end: 1, word: "京", value: -11)]
    )
    let clauses = treeClauses(conversionTree(top: registered, text: "検証専用語", count: 3, snapshot: snapshot))
    #expect(clauses.count == 1)
    #expect(clauses[0]["zenzai_corrected"] as? Bool == false)
    // The converter's path for the same reading remains as an alternative; nodes of another path do not.
    #expect((clauses[0]["branches"] as! [[String: Any]]).map { $0["text"] as! String } == ["今日"])
    #expect(clauses[0]["probability"] as? Int == 50)
    // The Zenzai fix prefix marks the clause containing its last character when no draft exists.
    let fixed = ConversionTreeSnapshot(best: top, paths: [top], zenzaiFixPrefixes: ["今"])
    #expect(treeClauses(conversionTree(top: top, text: "今日", count: 3, snapshot: fixed))[0]["zenzai_corrected"] as? Bool == true)
    #expect(draftText([word("今日", "キョウ", .一般名詞, -1), word("は", "ハ", .係助詞ハ, -1)], start: 1, end: 4) == nil)
}
