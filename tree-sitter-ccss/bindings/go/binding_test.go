package tree_sitter_ccss_test

import (
	"testing"

	tree_sitter "github.com/tree-sitter/go-tree-sitter"
	tree_sitter_ccss "www.github.com/ccss-lang/ccss/bindings/go"
)

func TestCanLoadGrammar(t *testing.T) {
	language := tree_sitter.NewLanguage(tree_sitter_ccss.Language())
	if language == nil {
		t.Errorf("Error loading Compositional CSS grammar")
	}
}
