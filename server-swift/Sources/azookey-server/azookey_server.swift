import KanaKanjiConverterModule
import Foundation
import ffi

// The Rust server serializes all FFI calls; these functions run on its worker threads.
nonisolated(unsafe) var converter: KanaKanjiConverter?
nonisolated(unsafe) var composingText = ComposingText()
// Reading edits use their own lock in Rust and never touch the converter or its inference state.
nonisolated(unsafe) var readingText = ComposingText()
nonisolated(unsafe) var lastCandidates: [Candidate] = []
nonisolated(unsafe) var inputStyle: InputStyle = .roman2kana
nonisolated(unsafe) var userEntries: [DicdataElement] = []
// stopComposition() also clears the converter's private lastData, which links consecutive
// commits for learning. Bridge it ourselves when the next input continues the committed text.
nonisolated(unsafe) var converterLastDataCleared = true
nonisolated(unsafe) var lastCommitted: (text: String, data: DicdataElement)?
// Resolved once per configuration load instead of touching the file system on every request.
nonisolated(unsafe) var memoryURL = URL(filePath: "")
nonisolated(unsafe) var userDictionaryURL = URL(filePath: "")
nonisolated(unsafe) var emojiURL = URL(filePath: "")

nonisolated(unsafe) var execURL = URL(filePath: "")
nonisolated(unsafe) var config: [String : Any] = [
    "enable": false,
    "profile": "",
    "runtimeUseZenzai": true,
    "inferenceLimit": 1,
]

func ensureDirectory(_ url: URL) {
    do {
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    } catch {
        print("Failed to create directory \(url.path): \(error)")
    }
}

func appSupportURL() -> URL {
    if let appDataPath = ProcessInfo.processInfo.environment["APPDATA"] {
        return URL(filePath: appDataPath).appendingPathComponent("Azookey", isDirectory: true)
    }
    return execURL.appendingPathComponent("Azookey", isDirectory: true)
}

func memoryDirectoryURL() -> URL {
    let url = appSupportURL().appendingPathComponent("memory", isDirectory: true)
    ensureDirectory(url)
    return url
}

func userDictionaryDirectoryURL() -> URL {
    let url = appSupportURL().appendingPathComponent("user_dictionary", isDirectory: true)
    ensureDirectory(url)
    return url
}

func emojiDictionaryURL() -> URL {
    let directory = execURL.appendingPathComponent("EmojiDictionary", isDirectory: true)
    for name in [
        "emoji_all_E16.0.txt",
        "emoji_all_E15.1.txt",
        "emoji_all_E15.0.txt",
        "emoji_all_E14.0.txt",
        "emoji_all_E13.1.txt",
    ] {
        let candidate = directory.appendingPathComponent(name, isDirectory: false)
        if FileManager.default.fileExists(atPath: candidate.path) {
            return candidate
        }
    }
    return directory.appendingPathComponent("emoji_all_E15.1.txt", isDirectory: false)
}

/// Zenzai writes the prompt and the candidate into one 512-token batch without a bounds check,
/// at about one token per character. The reading counts twice (input and candidate); 128 tokens
/// stay reserved for tags, the 25-character profile, and user dictionary notes. Right context, the
/// text the reading continues into, gets up to the converter's default 40 characters first; left
/// context gets what remains, and a reading that cannot fit skips Zenzai instead of overrunning the batch.
func zenzaiContextLengths(reading: String, rightContext: String) -> (left: Int, right: Int)? {
    let remaining = 512 - 128 - 2 * reading.count
    guard remaining >= 0 else { return nil }
    let right = min(40, rightContext.count, remaining)
    return (min(128, remaining - right), right)
}

func zenzaiMode(context: String, rightContext: String, reading: String) -> ConvertRequestOptions.ZenzaiMode {
    let modelPath = (config["model_path"] as? String) ?? ""
    // Only the bundled zenz-v3.2 was trained with right context; an older model given by path
    // would read its tag as noise.
    let rightContext = modelPath.isEmpty ? rightContext : ""
    guard (config["runtimeUseZenzai"] as? Bool) ?? true,
          (config["enable"] as? Bool) ?? false,
          let contextLengths = zenzaiContextLengths(reading: reading, rightContext: rightContext) else {
        return .off
    }

    let profile = (config["profile"] as? String) ?? ""
    let personal = (config["personalizationText"] as? String) ?? ""
    let combinedProfile = [profile, personal].filter { !$0.isEmpty }.joined(separator: "\n")
    return .on(
        weight: modelPath.isEmpty ? execURL.appendingPathComponent("zenz.gguf") : URL(filePath: modelPath),
        inferenceLimit: (config["inferenceLimit"] as? Int) ?? 1,
        requestRichCandidates: true,
        personalizationMode: nil,
        versionDependentMode: .v3(
            .init(
                profile: combinedProfile.isEmpty ? nil : combinedProfile,
                leftSideContext: context.isEmpty ? nil : context,
                rightSideContext: rightContext.isEmpty ? nil : rightContext,
                // The converter's default is 40; the client sends up to 128 UTF-16 units.
                maxLeftSideContextLength: contextLengths.left,
                maxRightSideContextLength: contextLengths.right,
                enableAlignmentSeparator: true
            )
        )
    )
}

func getOptions(context: String = "", rightContext: String = "", reading: String = "", predictionOnly: Bool = false) -> ConvertRequestOptions {
    let emojiURL = emojiURL
    return ConvertRequestOptions(
        N_best: max(1, min(32, (config["max_candidates"] as? Int) ?? 16)),
        requireJapanesePrediction: ((config["prediction"] as? Bool) ?? true) ? .manualMix : .disabled,
        requireEnglishPrediction: .disabled,
        keyboardLanguage: .ja_JP,
        englishCandidateInRoman2KanaInput: true,
        fullWidthRomanCandidate: true,
        learningType: ((config["learning"] as? Bool) ?? true) ? .inputAndOutput : .nothing,
        memoryDirectoryURL: memoryURL,
        sharedContainerURL: userDictionaryURL,
        textReplacer: .init(emojiDataProvider: { emojiURL }),
        specialCandidateProviders: ((config["dynamic_candidates"] as? Bool) ?? true)
            ? KanaKanjiConverter.defaultSpecialCandidateProviders : [],
        zenzaiMode: predictionOnly && !((config["live_conversion"] as? Bool) ?? false) ? .off : zenzaiMode(context: context, rightContext: rightContext, reading: reading),
        preloadDictionary: true,
        experimentalZenzaiPredictiveInput: (!predictionOnly || ((config["live_conversion"] as? Bool) ?? false)) && ((config["zenzai_prediction"] as? Bool) ?? false)
            && ((config["prediction"] as? Bool) ?? true),
        typoCorrectionMode: ((config["typo_correction"] as? Bool) ?? true) ? .enabled : .disabled,
        metadata: .init(versionString: "Azookey for Windows")
    )
}

class SimpleComposingText {
    init(text: String, cursor: Int) {
        self.text = UnsafeMutablePointer<CChar>(mutating: text.utf8String)!
        self.cursor = cursor
    }

    var text: UnsafeMutablePointer<CChar>
    var cursor: Int
}

struct SComposingText {
    var text: UnsafeMutablePointer<CChar>
    var cursor: Int
}

func constructCandidateString(candidate: Candidate, hiragana _: String) -> String {
    return candidate.text
}

/// Reload converter settings and dictionary; return a caller-owned C error string, empty on success.
@_silgen_name("LoadConfig")
public func load_config() -> UnsafeMutablePointer<CChar> {
    do {
        let data = try Data(contentsOf: appSupportURL().appendingPathComponent("settings.json"))
        guard let json = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return _strdup("Settings must be a JSON object")!
        }
        let zenzai = (json["zenzai"] as? [String: Any]) ?? [:]
        let conversion = (json["conversion"] as? [String: Any]) ?? [:]
        var next = config
        next["enable"] = (zenzai["enable"] as? Bool) ?? false
        next["profile"] = (zenzai["profile"] as? String) ?? ""
        next["model_path"] = (zenzai["model_path"] as? String) ?? ""
        next["inferenceLimit"] = (zenzai["inference_limit"] as? Int) ?? 2
        next["zenzai_prediction"] = (zenzai["prediction"] as? Bool) ?? false
        next["learning"] = ((json["learning"] as? [String: Any])?["enable"] as? Bool) ?? true
        for key in ["prediction", "typo_correction", "dynamic_candidates", "max_candidates", "live_conversion"] {
            next[key] = conversion[key]
        }
        next["personalizationText"] = try personalizationText(zenzai)
        let style = (conversion["input_style"] as? String) ?? "default"
        var nextStyle: InputStyle = .roman2kana
        if style == "azik" {
            nextStyle = .mapped(id: .defaultAZIK)
        } else if style == "custom" {
            let path = (conversion["custom_input_table_path"] as? String) ?? ""
            let url = path.isEmpty ? appSupportURL().appendingPathComponent("input_table.tsv") : URL(filePath: path)
            let custom = try String(contentsOf: url, encoding: .utf8)
            let standard = try InputStyleManager.exportTable(.defaultRomanToKana)
            let mergedURL = appSupportURL().appendingPathComponent("input_table_merged.tsv")
            try (standard + "\n" + custom).write(to: mergedURL, atomically: true, encoding: .utf8)
            let table = try InputStyleManager.loadTable(from: mergedURL)
            InputStyleManager.registerInputStyle(table: table, for: "windows-custom")
            nextStyle = .mapped(id: .tableName("windows-custom"))
        }
        let dictionaryURL = appSupportURL().appendingPathComponent("user_dictionary.tsv")
        let entries = FileManager.default.fileExists(atPath: dictionaryURL.path)
            ? try parseUserDictionary(String(contentsOf: dictionaryURL, encoding: .utf8)) : []
        config = next
        inputStyle = nextStyle
        memoryURL = memoryDirectoryURL()
        userDictionaryURL = userDictionaryDirectoryURL()
        emojiURL = emojiDictionaryURL()
        composingText = ComposingText()
        converter?.stopComposition()
        converterLastDataCleared = true
        userEntries = entries
        converter?.importDynamicUserDictionary(entries)
        return _strdup("")!
    } catch {
        return _strdup("Failed to load configuration: \(error)")!
    }
}

/// Read up to 4096 UTF-8 characters when personalization is enabled and a path is supplied.
func personalizationText(_ zenzai: [String: Any]) throws -> String {
    guard (zenzai["enable"] as? Bool) ?? false,
          (zenzai["personalization"] as? Bool) ?? false else { return "" }
    let path = (zenzai["personalization_path"] as? String) ?? ""
    // Enabling the switch before selecting a file must never read the working directory.
    guard !path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return "" }
    return String(try String(contentsOf: URL(filePath: path), encoding: .utf8).prefix(4096))
}

func toKatakana(_ text: String) -> String {
    String(String.UnicodeScalarView(text.unicodeScalars.map { scalar in
        (0x3041...0x3096).contains(scalar.value) ? UnicodeScalar(scalar.value + 0x60)! : scalar
    }))
}

func parseUserDictionary(_ text: String) -> [DicdataElement] {
    text.split(whereSeparator: \.isNewline).compactMap { line in
        let fields = line.split(separator: "\t", omittingEmptySubsequences: false)
        guard fields.count >= 2, !fields[0].isEmpty, !fields[1].isEmpty else { return nil }
        let part = fields.count > 2 ? String(fields[2]) : ""
        let cid: CIDData = switch part {
        case "固有名詞": .固有名詞
        case "人名", "人名一般": .人名一般
        case "姓", "人名姓": .人名姓
        case "名", "人名名": .人名名
        case "地名", "地名一般": .地名一般
        case "組織", "固有名詞組織": .固有名詞組織
        case "数", "数詞": .数
        case "記号": .記号
        default: .一般名詞
        }
        return DicdataElement(word: String(fields[1]), ruby: toKatakana(String(fields[0])),
            cid: cid.cid, mid: MIDData.一般.mid, value: -5, metadata: .isFromUserDictionary)
    }
}

@_silgen_name("Initialize")
public func initialize(
    path: UnsafePointer<CChar>,
    use_zenzai: Bool
) -> UnsafeMutablePointer<CChar> {
    let path = String(cString: path)
    execURL = URL(filePath: path)
    config["runtimeUseZenzai"] = use_zenzai
    // Build the English word index while the kana-kanji dictionary and model load.
    // The static initializer runs once; the check below waits for it if it is still running.
    DispatchQueue.global(qos: .userInitiated).async { _ = MixedInput.dictionary }

    let error = load_config()
    if error.pointee != 0 { return error }
    free(error)
    ensureDirectory(appSupportURL())

    converter = KanaKanjiConverter(
        dictionaryURL: execURL.appendingPathComponent("Dictionary", isDirectory: true),
        preloadDictionary: true
    )
    converter?.setKeyboardLanguage(.ja_JP)
    converter?.importDynamicUserDictionary(userEntries)

    // Warm the paths of the user's first prediction and Space with a sentence and context.
    // A one-character warm-up left about 50 ms of one-time setup to the first conversion.
    var warmup = ComposingText()
    warmup.insertAtCursorPosition("kyouhaiitenkidesune", inputStyle: .roman2kana)
    for predictionOnly in [true, false] {
        var options = getOptions(context: "日本語入力を準備しています。", reading: warmup.convertTarget,
            predictionOnly: predictionOnly)
        if !predictionOnly {
            options.requireJapanesePrediction = .disabled
            options.experimentalZenzaiPredictiveInput = false
        }
        _ = converter?.requestCandidates(warmup, options: options)
        converter?.stopComposition()
    }
    if case .failure(let error) = MixedInput.dictionary {
        return _strdup("Failed to load English dictionary: \(error)")!
    }
    return _strdup("")!
}

@_silgen_name("AppendText")
public func append_text(
    input: UnsafePointer<CChar>,
    cursorPtr: UnsafeMutablePointer<Int32>
) -> UnsafeMutablePointer<CChar> {
    let inputString = String(cString: input)
    composingText.insertAtCursorPosition(inputString, inputStyle: inputStyle)

    cursorPtr.pointee = Int32(composingText.convertTargetCursorPosition)
    return _strdup(composingText.convertTarget)!
}

@_silgen_name("EditReading")
public func edit_reading(input: UnsafePointer<CChar>, operation: Int32, count: Int32) -> UnsafeMutablePointer<CChar> {
    switch operation {
    case 0:
        let text = String(cString: input)
        MixedInput.update(&readingText, raw: MixedInput.raw(readingText) + text, style: inputStyle)
    case 1:
        readingText.deleteBackwardFromCursorPosition(count: 1)
        MixedInput.update(&readingText, raw: MixedInput.raw(readingText), style: inputStyle)
    case 2:
        readingText.prefixComplete(composingCount: .surfaceCount(Int(count)))
        MixedInput.update(&readingText, raw: MixedInput.raw(readingText), style: inputStyle)
    case 3: readingText = ComposingText()
    default: preconditionFailure("Unknown reading operation")
    }
    return _strdup(readingText.convertTarget)!
}

@_silgen_name("GetReadingInput")
public func get_reading_input() -> UnsafeMutablePointer<CChar> {
    let text = readingText.input.compactMap { element -> Character? in
        if case .character(let character) = element.piece { return character }
        return nil
    }
    return _strdup(String(text))!
}

@_silgen_name("RemoveText")
public func remove_text(
    cursorPtr: UnsafeMutablePointer<Int32>
) -> UnsafeMutablePointer<CChar> {
    composingText.deleteBackwardFromCursorPosition(count: 1)

    cursorPtr.pointee = Int32(composingText.convertTargetCursorPosition)
    return _strdup(composingText.convertTarget)!
}

@_silgen_name("MoveCursor")
public func move_cursor(
    offset: Int32,
    cursorPtr: UnsafeMutablePointer<Int32>
) -> UnsafeMutablePointer<CChar> {
    let cursor = composingText.moveCursorFromCursorPosition(count: Int(offset))

    cursorPtr.pointee = Int32(cursor)
    return _strdup(composingText.convertTarget)!
}

@_silgen_name("ClearText")
public func clear_text() {
    composingText = ComposingText()
    lastCandidates = []
    converter?.stopComposition()
    converterLastDataCleared = true
}

@_silgen_name("ResetLearning")
public func reset_learning() {
    converter?.resetMemory()
    lastCommitted = nil
}

@_silgen_name("CommitCandidate")
public func commit_candidate(reading: UnsafePointer<CChar>, text: UnsafePointer<CChar>) {
    guard (config["learning"] as? Bool) ?? true, let converter else { return }
    let ruby = toKatakana(String(cString: reading))
    let word = String(cString: text)
    let candidate = lastCandidates.first {
        $0.text == word && $0.data.map(\.ruby).joined() == ruby
    } ?? Candidate(text: word, value: -5, composingCount: .surfaceCount(ruby.count),
        lastMid: MIDData.一般.mid,
        data: [DicdataElement(word: word, ruby: ruby, cid: CIDData.一般名詞.cid, mid: MIDData.一般.mid, value: -5)])
    converter.setCompletedData(candidate)
    // Same data the converter builds from its own lastData: [previous] + candidate.data.
    var learned = candidate
    if converterLastDataCleared, let lastCommitted,
       continuesCommittedText((config["context"] as? String) ?? "", lastCommitted.text) {
        learned.data = [lastCommitted.data] + candidate.data
    }
    converter.updateLearningData(learned)
    converterLastDataCleared = false
    lastCommitted = candidate.data.last.map { (word, $0) }
}

/// Whether the text before the current input ends with the previously committed text.
/// The context holds at most 128 UTF-16 units, so a longer commit is matched by its tail.
func continuesCommittedText(_ context: String, _ committed: String) -> Bool {
    !committed.isEmpty && context.hasSuffix(committed.suffix(16))
}

/// Persist learning in one batch; the Rust server calls this after commits settle.
@_silgen_name("SaveLearning")
public func save_learning() {
    converter?.commitUpdateLearningData()
}

@_silgen_name("FreeText")
public func free_text(_ pointer: UnsafeMutablePointer<CChar>) { free(pointer) }

@_silgen_name("GetZenzaiStatus")
public func get_zenzai_status() -> UnsafeMutablePointer<CChar> {
    _strdup(converter?.zenzStatus ?? "")!
}

@_silgen_name("FreeCandidates")
public func free_candidates(_ pointer: UnsafeMutablePointer<UnsafeMutablePointer<FFICandidate>?>, _ count: Int32) {
    for index in 0..<Int(count) {
        if let item = pointer[index] {
            free(item.pointee.text)
            free(item.pointee.subtext)
            free(item.pointee.hiragana)
            free(item.pointee.clauses)
            item.deinitialize(count: 1)
            item.deallocate()
        }
    }
    pointer.deinitialize(count: Int(count))
    pointer.deallocate()
}

func to_list_pointer(_ list: [FFICandidate]) -> UnsafeMutablePointer<UnsafeMutablePointer<FFICandidate>?> {
    let pointer = UnsafeMutablePointer<UnsafeMutablePointer<FFICandidate>?>.allocate(capacity: list.count)
    for (i, item) in list.enumerated() {
        let entry = UnsafeMutablePointer<FFICandidate>.allocate(capacity: 1)
        entry.initialize(to: item)
        pointer.advanced(by: i).initialize(to: entry)
    }
    return pointer
}

@_silgen_name("GetComposedText")
public func get_composed_text(lengthPtr: UnsafeMutablePointer<Int32>) -> UnsafeMutablePointer<UnsafeMutablePointer<FFICandidate>?> {
    collect_candidates(lengthPtr: lengthPtr, predictionOnly: false)
}

/// With `includeTree`, `treePtr` receives a caller-owned JSON tree of the first conversion, or
/// stays null when there is none; it is never collected otherwise.
@_silgen_name("GetSnapshotCandidates")
public func get_snapshot_candidates(input: UnsafePointer<CChar>, rawInput: UnsafePointer<CChar>, predictionOnly: Bool, includeTree: Bool, treePtr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>, lengthPtr: UnsafeMutablePointer<Int32>) -> UnsafeMutablePointer<UnsafeMutablePointer<FFICandidate>?> {
    treePtr.pointee = nil
    let raw = String(cString: rawInput)
    let next = raw.isEmpty ? String(cString: input) : raw
    if !next.hasPrefix(MixedInput.raw(composingText)) {
        converter?.stopComposition()
        converterLastDataCleared = true
    }
    MixedInput.update(&composingText, raw: next, style: raw.isEmpty ? .direct : inputStyle)
    // Finish only for this request; later edits continue from the typed strokes.
    let typed = composingText
    defer { composingText = typed }
    if !predictionOnly { MixedInput.finish(&composingText) }
    return collect_candidates(lengthPtr: lengthPtr, predictionOnly: predictionOnly, normalOnly: !predictionOnly,
        treePtr: includeTree && !predictionOnly ? treePtr : nil)
}

func collect_candidates(lengthPtr: UnsafeMutablePointer<Int32>, predictionOnly: Bool, normalOnly: Bool = false,
    treePtr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>? = nil) -> UnsafeMutablePointer<UnsafeMutablePointer<FFICandidate>?> {
    let hiragana = composingText.convertTarget
    let contextString = (config["context"] as? String) ?? ""
    let rightContext = (config["right_context"] as? String) ?? ""
    var options = getOptions(context: contextString, rightContext: rightContext, reading: hiragana,
        predictionOnly: predictionOnly)
    if normalOnly {
        options.requireJapanesePrediction = .disabled
        options.experimentalZenzaiPredictiveInput = false
    }
    options.includeConversionTree = treePtr != nil
    guard let converter else {
        lengthPtr.pointee = 0
        return to_list_pointer([])
    }
    let converted = converter.requestCandidates(composingText, options: options)
    lastCandidates = converted.mainResults + converted.predictionResults
    // Registered words take priority while remaining available to compound conversion.
    let katakana = toKatakana(hiragana)
    let matched = userEntries.filter { katakana.hasPrefix($0.ruby) }
    let registered = matched.map { entry in
        Candidate(text: entry.word, value: -5, composingCount: .surfaceCount(entry.ruby.count),
            lastMid: entry.mid, data: [entry])
    }
    // Keep predictions separate from conversions so live preview never completes untyped text.
    let limit = max(1, min(100, (config["max_candidates"] as? Int) ?? 16))
    let predictions = Array(converted.predictionResults.prefix(predictionOnly ? limit : max(0, limit - 1)))
    // A word registered for only the start of the reading follows the best whole conversion,
    // so registering a short word cannot turn every longer input into a partial conversion.
    let exact = registered.filter { $0.data.first?.ruby == katakana }
    let partial = registered.filter { $0.data.first?.ruby != katakana }
    let normal = exact + converted.mainResults.prefix(1) + partial + converted.mainResults.dropFirst()
    let candidates = predictionOnly ? predictions.map { ($0, true) }
        : normal.prefix(limit - predictions.count).map { ($0, false) }
            + predictions.map { ($0, true) }
    var result: [FFICandidate] = []
    var seen: Set<String> = []

    for (candidate, isPrediction) in candidates {
        var afterComposingText = composingText
        afterComposingText.prefixComplete(composingCount: candidate.composingCount)
        let correspondingCount = composingText.convertTarget.count - afterComposingText.convertTarget.count
        guard seen.insert("\(candidate.text)\t\(correspondingCount)").inserted else { continue }
        let text = _strdup(constructCandidateString(candidate: candidate, hiragana: hiragana))
        let hiragana = _strdup(hiragana)
        let subtext = _strdup(afterComposingText.convertTarget)

        let clauses = candidateClauses(candidate, count: correspondingCount)
        result.append(FFICandidate(text: text, subtext: subtext, hiragana: hiragana, correspondingCount: Int32(correspondingCount), isPrediction: isPrediction ? 1 : 0, clauses: _strdup(clauses)))
        if let treePtr, treePtr.pointee == nil, !isPrediction {
            treePtr.pointee = _strdup(conversionTreeJSON(
                top: candidate,
                text: constructCandidateString(candidate: candidate, hiragana: composingText.convertTarget),
                count: correspondingCount,
                snapshot: converted.conversionTreeSnapshot
            ))
        }
        if result.count >= limit { break }
    }

    lengthPtr.pointee = Int32(result.count)

    return to_list_pointer(result)
}

func candidateClauses(_ candidate: Candidate, count: Int) -> String {
    let display = constructCandidateString(candidate: candidate, hiragana: composingText.convertTarget)
    var clauses: [[String: Any]] = clauseSpans(candidate.data).map {
        ["text": $0.text, "corresponding_count": $0.rubyCount]
    }
    // Templates and non-dictionary candidates form a single indivisible clause.
    if clauses.compactMap({ $0["text"] as? String }).joined() != display
        || clauses.compactMap({ $0["corresponding_count"] as? Int }).reduce(0, +) != count {
        clauses = [["text": display, "corresponding_count": count]]
    }
    let data = try! JSONSerialization.data(withJSONObject: clauses)
    return String(decoding: data, as: UTF8.self)
}

@_silgen_name("ShrinkText")
public func shrink_text(
    offset: Int32
) -> UnsafeMutablePointer<CChar>  {
    var afterComposingText = composingText
    afterComposingText.prefixComplete(composingCount: .surfaceCount(Int(offset)))
    composingText = afterComposingText

    return _strdup(composingText.convertTarget)!
}

@_silgen_name("SetContext")
public func set_context(
    context: UnsafePointer<CChar>,
    rightContext: UnsafePointer<CChar>
) {
    let contextString = String(cString: context)
    config["context"] = contextString
    config["right_context"] = String(cString: rightContext)
}
