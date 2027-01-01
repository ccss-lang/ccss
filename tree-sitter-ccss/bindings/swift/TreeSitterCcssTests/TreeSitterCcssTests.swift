import XCTest
import SwiftTreeSitter
import TreeSitterCcss

final class TreeSitterCcssTests: XCTestCase {
    func testCanLoadGrammar() throws {
        let parser = Parser()
        let language = Language(language: tree_sitter_ccss())
        XCTAssertNoThrow(try parser.setLanguage(language),
                         "Error loading Compositional CSS grammar")
    }
}
