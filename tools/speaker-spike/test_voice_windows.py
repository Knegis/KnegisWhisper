import unittest

from compare_windows import tally
from voice_windows import align, compare, contextual, corroborate, match, read_turns, separation


class VoiceWindowsTests(unittest.TestCase):
    def test_templates_compete_as_people(self):
        a = [1., 0.] + [0.]*510
        b = [0., 1.] + [0.]*510
        profiles = {"a": [a, a], "b": [b]}
        for method in ("centroid", "nearest", "top_two"):
            scores = compare(profiles, [a, b], method)
            self.assertEqual(list(map(match, scores)), ["a", "b"])
        self.assertIsNone(match({"a": .92, "b": .91}))
        self.assertIsNone(match({"a": .89, "b": .12}))

    def test_resnet_threshold_is_used_for_context_too(self):
        rows = [{"a": .7, "b": .3}, {"a": .45, "b": .3}]
        self.assertEqual(contextual(rows, [1, 1]), [None, None])
        self.assertEqual(contextual(rows, [1, 1], threshold=.525), ["a", "a"])

    def test_nearest_keeps_individual_examples(self):
        a = [1., 0.] + [0.]*510
        b = [0., 1.] + [0.]*510
        profiles = {"a": [a, b]}
        self.assertEqual(match(compare(profiles, [a], "nearest")[0]), "a")
        for method in ("centroid", "top_two"):
            self.assertIsNone(match(compare(profiles, [a], method)[0]))

    def test_context_never_crosses_boundary_or_cascades(self):
        strong = {"a": .98, "b": .6}
        weak = {"a": .85, "b": .76}
        other = {"b": .99, "a": .5}
        self.assertEqual(contextual([strong, weak, weak, weak], [0]*4),
                         ["a", "a", "a", None])
        self.assertEqual(contextual([strong, weak, other], [0]*3), ["a", None, "b"])
        for labels in ([0, 1, 0], [0, None, 0], [None, 0, 0]):
            self.assertEqual(contextual([strong, weak, weak], labels), ["a", None, None])
        self.assertEqual(contextual([strong, {"a": .88, "b": .89}], [0, 0]), ["a", None])

    def test_overlap_sparse_audio_and_missing_audio_block_context(self):
        turns = read_turns("Started\n0 -- 10 speaker_00\n6 -- 7 speaker_01\n10 -- 12 speaker_00")
        self.assertEqual(align(turns, 4), ([0, 0, 0, None], [0, None, None, None]))
        with self.assertRaises(ValueError):
            read_turns("0 -- 1 speaker_00\n2 -- 1 speaker_01")

    def test_separation_counts_both_errors_and_excludes_skips(self):
        stats = separation([0, 1, 1, None, 0], ["a", "a", "b", "c", None])
        self.assertEqual(dict(stats), dict(same=1, split=1, different=2, merged=1, missing=1))

    def test_blind_labels_distinguish_guests_and_skips(self):
        stats = tally(["a", "b", None, "a", None, "a"],
                      ["a", "a", "b", "guest", "guest", None], {"a", "b"})
        self.assertEqual(dict(stats), dict(correct=1, wrong=1, missed=1, unknown=2,
                                           false_accept=1, skipped=1, named_skipped=1))

    def test_context_does_not_count_as_a_second_vote(self):
        names, groups = corroborate(["A", None], ["A", "A"], [0, 0], [(0, 10, 0)])
        self.assertEqual(names, [None, None])
        self.assertEqual(groups, [0, 0])

    def test_group_reunion_requires_consistency_and_no_overlap(self):
        for end, expected in [(5, True), (6, False)]:
            names, groups = corroborate(["A", "A"], ["A", "A"], [0, 1],
                                        [(0, end, 0), (5, 10, 1)])
            self.assertEqual(names, ["A", "A"])
            self.assertEqual(groups[0] == groups[1], expected)
        names, groups = corroborate(["A", "B", "A"], ["A", "B", "A"], [0, 0, 1],
                                    [(0, 10, 0), (10, 15, 1)])
        self.assertNotEqual(groups[0], groups[2])
        self.assertEqual(names, ["A", None, "A"])
