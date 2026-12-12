import unittest

from adder import add


class TestAdder(unittest.TestCase):
    def test_add(self):
        self.assertEqual(add(2, 2), 4)

    def test_add_zeros(self):
        self.assertEqual(add(0, 5), 5)


if __name__ == "__main__":
    unittest.main()
