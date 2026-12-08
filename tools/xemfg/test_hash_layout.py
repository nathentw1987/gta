import unittest
from hash_layout import convert

class WitnessMetadata(unittest.TestCase):
    def test_zero_count_dummy_edge_is_not_masked(self):
        source = """inline constexpr unsigned char f_0_bytes[]={1,2,3,4,5};
inline constexpr Edge f_0_edges[]={{0,0,0,0,0}};
inline constexpr Witness f_witnesses[]={{f_0_bytes,sizeof(f_0_bytes),f_0_edges,0,false}};
"""
        output = convert(source)
        self.assertIn('74f81fe167d99b4cb41d6d0ccda82278caee9f3e2f25d5e5a3936ff3dcec60d0', output)
        self.assertNotIn('_bytes', output)
        self.assertNotIn('1,2,3,4,5', output)

    def test_only_relative_displacement_is_masked(self):
        source = """inline constexpr unsigned char f_0_bytes[]={1,2,3,4,5,6};
inline constexpr Edge f_0_edges[]={{1,5,-1,1,0}};
inline constexpr Witness f_witnesses[]={{f_0_bytes,sizeof(f_0_bytes),f_0_edges,1,false}};
"""
        import hashlib
        self.assertIn(hashlib.sha256(bytes([1,0,0,0,0,6])).hexdigest(), convert(source))

if __name__ == '__main__':
    unittest.main()
