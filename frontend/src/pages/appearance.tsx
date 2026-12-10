import { changeConfig } from "@/lib/config";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { invoke } from "@tauri-apps/api/core";
import { FileCode, Layers, ListTree, Palette, Zap } from "lucide-react";
import { CSSProperties, useEffect, useState } from "react";
import { toast } from "sonner";

// A sample conversion: one clause fixed by Zenzai, one certain, one with close alternatives.
const TREE_SAMPLE = [
    { text: "子どもと", probability: 2, kind: "zenzai", branches: [["子供と", 98], ["こどもと", 0]] },
    { text: "公園で", probability: 64, kind: "contested", branches: [["公演で", 30], ["講演で", 6]] },
    { text: "遊ぶ", probability: 97, kind: "stable", branches: [["アソブ", 2]] },
] as const;

const TreePreview = ({ background, colors }: {
    background: string;
    colors: { background_color: string; accent_color: string; text_color: string };
}) => (
    <div className="tree-preview-desk">
        <div
            className={`tree-preview bg-${background}`}
            style={{
                "--theme-bg": colors.background_color,
                "--theme-fg": colors.text_color,
                "--tree-select": colors.accent_color,
            } as CSSProperties}
        >
            <div className="tree-preview-banner">
                <span className="tree-preview-spark">✦</span>
                子どもと公園で遊ぶのが好き
                <span className="tree-preview-key">Tab</span>
            </div>
            <div className="tree-preview-chain">
                {TREE_SAMPLE.map((clause, index) => (
                    <div key={clause.text} className="contents">
                        {index > 0 && <div className="tree-preview-edge" />}
                        <div className={`tree-preview-clause ${clause.kind}${index === 1 ? " active" : ""}`}>
                            <div className="tree-preview-node">
                                {clause.text}
                                {clause.kind === "zenzai" && <span className="tree-preview-badge">✦</span>}
                            </div>
                            <span className="tree-preview-prob">{clause.probability}</span>
                            <ol className="tree-preview-branches">
                                {clause.branches.map(([text, probability], branch) => (
                                    <li
                                        key={text}
                                        className="tree-preview-branch"
                                        data-selected={index === 1 && branch === 0 ? "" : undefined}
                                    >
                                        {text}
                                        <span className="tree-preview-branch-prob">{probability}</span>
                                    </li>
                                ))}
                            </ol>
                        </div>
                    </div>
                ))}
            </div>
        </div>
    </div>
);

export const Appearance = () => {
    const [value, setValue] = useState({
        background_color: "#FFFFFF",
        accent_color: "#2CB5FF",
        text_color: "#000000",
        custom_css: "",
        custom_css_enabled: false,
        candidate_window_style: "list",
        tree_background_style: "transparent",
        tree_live_preview: true,
    });
    const tree = value.candidate_window_style === "tree";

    useEffect(() => {
        invoke<any>("get_config")
            .then((data) => {
                setValue({
                    background_color: data.appearance?.background_color ?? "#FFFFFF",
                    accent_color: data.appearance?.accent_color ?? "#2CB5FF",
                    text_color: data.appearance?.text_color ?? "#000000",
                    custom_css: data.appearance?.custom_css ?? "",
                    custom_css_enabled: data.appearance?.custom_css_enabled ?? false,
                    candidate_window_style: data.appearance?.candidate_window_style ?? "list",
                    tree_background_style: data.appearance?.tree_background_style ?? "transparent",
                    tree_live_preview: data.appearance?.tree_live_preview ?? true,
                });
            })
            .catch(() => toast("設定の読み込みに失敗しました"));
    }, []);

    const updateAppearance = async (patch: Partial<typeof value>) => {
        const previous = value;
        setValue((prev) => ({ ...prev, ...patch }));
        try {
            await changeConfig((data) => {
                data.appearance = { ...data.appearance, ...patch };
            });
        } catch (error) {
            setValue(previous);
            toast(`設定の更新に失敗しました: ${String(error)}`);
        }
    };

    return (
        <div className="space-y-8">
            <section className="space-y-2">
                <h1 className="text-sm font-bold text-foreground">テーマ</h1>
                <div className="flex items-start gap-x-4 pb-8">
                    {tree ? (
                        <TreePreview background={value.tree_background_style} colors={value} />
                    ) : (
                    <div
                        className="candidate-main"
                        style={{
                            backgroundColor: value.background_color,
                            color: value.text_color,
                            borderColor: value.accent_color,
                        }}
                    >
                        <ol className="candidate-ol">
                            <li
                                className="candidate-li"
                                data-selected
                                style={{
                                    backgroundColor: value.accent_color + "33",
                                    outlineColor: value.accent_color,
                                }}
                            >
                                変換候補1
                            </li>
                            <li className="candidate-li">変換候補2</li>
                            <li className="candidate-li">変換候補3</li>
                        </ol>
                        <footer className="candidate-footer">
                            <svg width="16" height="11" viewBox="0 0 22 16" fill="none" xmlns="http://www.w3.org/2000/svg">
                                <path d="M3.5 8C4.59202 9.04403 7.54398 10.3978 13.5068 9.93754M1.25349 5.39919C2.77722 0.413397 8.08911 0.79692 10.9673 1.24436C14.2687 1.71311 20.8969 3.82675 20.9985 8.53129C21.1255 14.412 13.1894 15.3069 10.0784 14.9233C6.96748 14.5398 -0.46071 13.0696 1.25349 5.39919Z" stroke="#838384" strokeWidth="1.5" strokeLinecap="round"/>
                            </svg>
                        </footer>
                    </div>
                    )}
                    <div
                        className="border w-16 h-16 rounded-md flex items-center justify-center text-xl"
                        style={{
                            backgroundColor: value.background_color,
                            borderColor: value.accent_color,
                            color: value.text_color,
                        }}
                    >
                        あ
                    </div>
                </div>
                <div className="flex items-center space-x-4 rounded-md border p-4">
                    <ListTree />
                    <div className="flex-1 space-y-1">
                        <p className="text-sm font-medium leading-none">候補ウィンドウのスタイル</p>
                        <p className="text-xs text-muted-foreground">
                            ツリー表示では文節ごとの候補と確率を横に並べて表示します
                        </p>
                    </div>
                    <Select
                        value={value.candidate_window_style}
                        onValueChange={(candidate_window_style) => updateAppearance({ candidate_window_style })}
                    >
                        <SelectTrigger className="w-44"><SelectValue /></SelectTrigger>
                        <SelectContent>
                            <SelectItem value="list">リスト表示（標準）</SelectItem>
                            <SelectItem value="tree">ツリー表示</SelectItem>
                        </SelectContent>
                    </Select>
                </div>
                {tree && (
                    <>
                        <div className="flex items-center space-x-4 rounded-md border p-4">
                            <Layers />
                            <div className="flex-1 space-y-1">
                                <p className="text-sm font-medium leading-none">ツリー表示の背景スタイル</p>
                            </div>
                            <Select
                                value={value.tree_background_style}
                                onValueChange={(tree_background_style) => updateAppearance({ tree_background_style })}
                            >
                                <SelectTrigger className="w-44"><SelectValue /></SelectTrigger>
                                <SelectContent>
                                    <SelectItem value="transparent">透過（フローティング）</SelectItem>
                                    <SelectItem value="translucent">半透明パネル</SelectItem>
                                    <SelectItem value="solid">カード（テーマ色）</SelectItem>
                                </SelectContent>
                            </Select>
                        </div>
                        <div className="flex items-center space-x-4 rounded-md border p-4">
                            <Zap />
                            <div className="flex-1 space-y-1">
                                <p className="text-sm font-medium leading-none">入力中のリアルタイムツリー表示</p>
                                <p className="text-xs text-muted-foreground">
                                    ライブ変換オフ時でも入力中に裏で変換してツリーを表示します。動作が重い場合はオフにすると Space 変換時のみ表示します
                                </p>
                            </div>
                            <Switch
                                checked={value.tree_live_preview}
                                onCheckedChange={(tree_live_preview) => updateAppearance({ tree_live_preview })}
                            />
                        </div>
                    </>
                )}
                <div className="flex items-center space-x-4 rounded-md border p-4">
                    <Palette />
                    <div className="flex-1 space-y-1">
                        <p className="text-sm font-medium leading-none">背景色</p>
                    </div>
                    <input
                        type="color"
                        value={value.background_color}
                        onChange={(e) => updateAppearance({ background_color: e.target.value })}
                        className="w-8 h-8 rounded-full cursor-pointer border-0 p-0"
                    />
                </div>
                <div className="flex items-center space-x-4 rounded-md border p-4">
                    <Palette />
                    <div className="flex-1 space-y-1">
                        <p className="text-sm font-medium leading-none">アクセントカラー</p>
                    </div>
                    <input
                        type="color"
                        value={value.accent_color}
                        onChange={(e) => updateAppearance({ accent_color: e.target.value })}
                        className="w-8 h-8 rounded-full cursor-pointer border-0 p-0"
                    />
                </div>
                <div className="flex items-center space-x-4 rounded-md border p-4">
                    <Palette />
                    <div className="flex-1 space-y-1">
                        <p className="text-sm font-medium leading-none">テキストの色</p>
                    </div>
                    <input
                        type="color"
                        value={value.text_color}
                        onChange={(e) => updateAppearance({ text_color: e.target.value })}
                        className="w-8 h-8 rounded-full cursor-pointer border-0 p-0"
                    />
                </div>
                <div className="space-y-2 rounded-md border p-4">
                    <div className="flex items-center space-x-4">
                        <FileCode />
                        <div className="flex-1 space-y-1">
                            <p className="text-sm font-medium leading-none">カスタムCSS</p>
                            <p className="text-xs text-muted-foreground">
                                有効にした場合、上記の色設定は無視されます
                            </p>
                        </div>
                        <Switch
                            checked={value.custom_css_enabled}
                            onCheckedChange={(checked) => updateAppearance({ custom_css_enabled: checked })}
                        />
                    </div>
                    {value.custom_css_enabled && (
                        <Textarea
                            value={value.custom_css}
                            placeholder={"main { background-color: #1a1a1a; }"}
                            onChange={(e) => setValue((prev) => ({ ...prev, custom_css: e.target.value }))}
                            onBlur={() => updateAppearance({ custom_css: value.custom_css })}
                            className="font-mono text-xs"
                            rows={6}
                        />
                    )}
                </div>
            </section>
        </div>
    );
};
