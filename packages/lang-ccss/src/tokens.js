/* Hand-written tokenizers for CSS tokens that can't be expressed by Lezer's
   built-in tokenizer. Forked from @lezer/css 1.3.8 (MIT, Marijn Haverbeke). The
   edits: the explicit `.js` extension on the import, so the file runs as plain
   ESM without a bundler, and the tokenizers marked "CCSS:". */

import {ExternalTokenizer} from "@lezer/lr"
import {
  identifier, callee, VariableName,
  queryIdentifier, queryVariableName, QueryCallee,
  descendantOp, Unit, hashNameColor, doubleSlash, ComposeToken
} from "./parser.terms.js"

const space = [9, 10, 11, 12, 13, 32, 133, 160, 5760, 8192, 8193, 8194, 8195, 8196, 8197,
               8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288]
const colon = 58, parenL = 40, underscore = 95, bracketL = 91, dash = 45, period = 46,
      hash = 35, percent = 37, ampersand = 38, backslash = 92, newline = 10, asterisk = 42,
      slash = 47, semicolon = 59, braceL = 123, braceR = 125

function isAlpha(ch) { return ch >= 65 && ch <= 90 || ch >= 97 && ch <= 122 || ch >= 161 }

function isDigit(ch) { return ch >= 48 && ch <= 57 }

function isHex(ch) { return isDigit(ch) || ch >= 97 && ch <= 102 || ch >= 65 && ch <= 70 }

const identifierTokens = (id, varName, callee) => (input, stack) => {
  for (let inside = false, dashes = 0, i = 0;; i++) {
    let {next} = input
    if (isAlpha(next) || next == dash || next == underscore || (inside && isDigit(next))) {
      if (!inside && (next != dash || i > 0)) inside = true
      if (dashes === i && next == dash) dashes++
      input.advance()
    } else if (next == backslash && input.peek(1) != newline) {
      input.advance()
      if (isHex(input.next)) {
        do { input.advance() } while (isHex(input.next))
        if (input.next == 32) input.advance()
      } else if (input.next > -1) {
        input.advance()
      }
      inside = true
    } else {
      if (inside) input.acceptToken(
        dashes >= 2 && stack.canShift(VariableName) ? varName : next == parenL ? callee : id
      )
      break
    }
  }
}

export const identifiers = new ExternalTokenizer(
  identifierTokens(identifier, VariableName, callee),
  {contextual: true}
)
export const queryIdentifiers = new ExternalTokenizer(
  identifierTokens(queryIdentifier, queryVariableName, QueryCallee),
  {contextual: true}
)

export const descendant = new ExternalTokenizer(input => {
  if (space.includes(input.peek(-1))) {
    let {next} = input
    if (isAlpha(next) || next == underscore || next == hash || next == period ||
        next == asterisk || next == bracketL || next == colon && isAlpha(input.peek(1)) ||
        next == dash || next == ampersand)
      input.acceptToken(descendantOp)
  }
})

// CCSS: a `//` in brackets, which is text there and not a comment.
export const slashes = new ExternalTokenizer((input, stack) => {
  if (input.next == slash && input.peek(1) == slash && stack.canShift(doubleSlash)) {
    input.advance(2)
    input.acceptToken(doubleSlash)
  }
}, {contextual: true})

// CCSS: a composed class's name, up to a space, a `;`, a brace or a `/*`. One that starts with a
// comment is no name.
export const composeTokens = new ExternalTokenizer(input => {
  if (input.next == slash && input.peek(1) == slash) return
  for (let some = false;; some = true) {
    let {next} = input
    if (next < 0 || space.includes(next) || next == semicolon || next == braceL || next == braceR ||
        next == slash && input.peek(1) == asterisk) {
      if (some) input.acceptToken(ComposeToken)
      return
    }
    input.advance()
  }
})

export const unitToken = new ExternalTokenizer(input => {
  if (!space.includes(input.peek(-1))) {
    let {next} = input
    if (next == percent) { input.advance(); input.acceptToken(Unit) }
    if (isAlpha(next)) {
      do { input.advance() } while (isAlpha(input.next) || isDigit(input.next))
      input.acceptToken(Unit)
    }
  }
})

export function hashColor(name) {
  return /^#[a-f\d]{3}([a-f\d]{3}([a-f\d]{2})?)?$/i.test(name) ? hashNameColor : -1
}
