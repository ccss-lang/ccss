from unittest import TestCase

import tree_sitter
import tree_sitter_ccss


class TestLanguage(TestCase):
    def test_can_load_grammar(self):
        try:
            tree_sitter.Language(tree_sitter_ccss.language())
        except Exception:
            self.fail("Error loading Compositional CSS grammar")
