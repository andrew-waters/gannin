import CoreText
import SwiftUI
import UIKit

/// The font for commands, codes, paths and references on the phone: Berkeley Mono when its files
/// were added to the build, else the system's monospaced design.
///
/// Berkeley Mono is licensed, so its files are never committed: `GanninPhone/Fonts/` is
/// git-ignored, and files put there are bundled by the target's sources (run `xcodegen generate`
/// after adding them). Builds without them, CI's included, fall back.
enum CodeFont {
    /// The PostScript name of the Berkeley Mono face to use, nil when the build has none.
    static let name: String? = register()

    /// Registers the font files in the app's bundle for this process, and picks Berkeley Mono's
    /// regular face, else whichever of its faces sorts first.
    private static func register() -> String? {
        let urls = ["otf", "ttf"].flatMap { Bundle.main.urls(forResourcesWithExtension: $0, subdirectory: nil) ?? [] }
        var names: [String] = []
        for url in urls {
            guard let descriptors = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor] else { continue }
            CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
            for descriptor in descriptors {
                // Matched loosely, so "Berkeley Mono" and "BerkeleyMono" (and variants named after
                // it, such as "Berkeley Mono Variable") all count.
                let family = (CTFontDescriptorCopyAttribute(descriptor, kCTFontFamilyNameAttribute) as? String)?
                    .replacingOccurrences(of: " ", with: "").lowercased()
                guard family?.hasPrefix("berkeleymono") == true,
                      let name = CTFontDescriptorCopyAttribute(descriptor, kCTFontNameAttribute) as? String else { continue }
                names.append(name)
            }
        }
        return names.first { $0.hasSuffix("-Regular") } ?? names.sorted().first
    }
}

extension Font {
    /// Text in `style` for code (`CodeFont`), scaling with Dynamic Type as the system's styles do.
    static func code(_ style: Font.TextStyle) -> Font {
        guard let name = CodeFont.name else { return .system(style, design: .monospaced) }
        // The style's size at the default text size, which `relativeTo` scales from.
        let base = UIFont.preferredFont(forTextStyle: style.uiTextStyle, compatibleWith: UITraitCollection(preferredContentSizeCategory: .large)).pointSize
        return .custom(name, size: base, relativeTo: style)
    }
}

private extension Font.TextStyle {
    var uiTextStyle: UIFont.TextStyle {
        switch self {
        case .largeTitle: .largeTitle
        case .title: .title1
        case .title2: .title2
        case .title3: .title3
        case .headline: .headline
        case .subheadline: .subheadline
        case .callout: .callout
        case .footnote: .footnote
        case .caption: .caption1
        case .caption2: .caption2
        default: .body
        }
    }
}
