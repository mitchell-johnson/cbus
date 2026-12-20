"""CNI2 CCP write encoder for authorised site configuration.

Implements the T32 wire format used by C-Gate 3.4.0.2001. The fixed
substitution and multiplication constants are protocol parameters.
Use only for compatibility with CNI2, never for new protocols.
"""
from struct import iter_unpack

MASK = 0xffffffff
CONSTANT = 1771488570
SBOX = (
    0xa3aa1887, 0xd75e435c, 0x0965c042, 0x830e6ef4, 0xf857ee20, 0x4884fed3, 0xf666c502, 0xf454e8ae,
    0xb32ee9d9, 0x211f38d4, 0x15829b5d, 0x785cdf3c, 0x99864249, 0xb12e3963, 0xaff4429f, 0xf9432c35,
    0xe7f40325, 0x2dc0dd70, 0x4d973ded, 0x8a02dc5e, 0xce175b42, 0x4c0012bf, 0xca94d78c, 0x2eaab26b,
    0x52c11b9a, 0x95168146, 0xd9ea8ec5, 0x1e8ac28f, 0x4eed5c0f, 0x38b4101c, 0x442db082, 0x280929e1,
    0x0a1843de, 0xdf8299fc, 0x022fbc4b, 0xa03915dd, 0x17a803fa, 0xf146b2de, 0x60233342, 0x68cee7c3,
    0x12d607ef, 0xb797ebab, 0x7a7f859b, 0xc31f2e2f, 0xe95b71da, 0xfae2269a, 0x3d39c3d1, 0x53a56b36,
    0x96c9def2, 0x84c9fc5f, 0x6b27b3a3, 0xbaa56ddf, 0xf225b510, 0x630f85a7, 0x9ae82e71, 0x19cb8816,
    0x7c951e2a, 0xaef5f6af, 0xe5cbc2b3, 0xf54ff55d, 0xf76b6214, 0x160b83e3, 0x6a9ea6f5, 0xa2e041af,
    0x392f1f17, 0xb63b99ee, 0x7ba65ec0, 0x0f7016c6, 0xc17709a4, 0x93326e01, 0x81b280d9, 0x1bfb1418,
    0xeeaff227, 0xb4548203, 0x1a6b9d96, 0xea17a8c0, 0xd0d5bf6e, 0x91ee7888, 0x2ffcfe64, 0xb8a193cd,
    0x550d0184, 0xb9ae4930, 0xda014f36, 0x85a87088, 0x3fad6c2a, 0x4122c678, 0xbf204de7, 0xe0c2e759,
    0x5a00248e, 0x583b446b, 0x800d9fc2, 0x5f14a895, 0x666cc3a1, 0x0bfef170, 0xd8c19155, 0x907b8a66,
    0x351b5e69, 0xd5a8623e, 0xc0bdfa35, 0xa7f068cc, 0x333a6acd, 0x0655e936, 0x65602db9, 0x69df13c1,
    0x450bb16d, 0x0080b83c, 0x94b23763, 0x56d8a911, 0x6db6bc13, 0x985579d7, 0x9b5c2fa8, 0x76f4196e,
    0x97db5476, 0xfc64a866, 0xb26e16ad, 0xc27fc515, 0xb06feb3c, 0xfec8a306, 0xdb6799d9, 0x201a9133,
    0xe12466dd, 0xebeb5dcd, 0xd6118f50, 0xe4afb226, 0xddb9cef3, 0x47b36189, 0x4a7a19b1, 0x1dc73084,
    0x427ded5c, 0xed8bc58f, 0x9edde421, 0x6e1e47fb, 0x49cc715e, 0x3cc0ff99, 0xcd122f0f, 0x43d25184,
    0x277a5e6c, 0xd2bf18bc, 0x07d7c6e0, 0xd4b7e420, 0xde1f523f, 0xc7d9b8a2, 0x67da1a6b, 0x18888c02,
    0x89d1e354, 0xcbba7d79, 0x30cc7753, 0x1f2d9655, 0x8d829da1, 0xc61590a7, 0x8fc1c149, 0xaa537f1c,
    0xc8779b69, 0x7471f2b7, 0xdc3c58fa, 0xc9dc4418, 0x5d8c8c76, 0x5c20d9f0, 0x31a80d4d, 0xa474c473,
    0x709410e9, 0x880e4211, 0x61c8082b, 0x2c6b334a, 0x9ff68ed2, 0x0d43cc1b, 0x2b3c0ff3, 0x87e564a0,
    0x50f55a4f, 0x8240f8e7, 0x54a7f15f, 0x6400fe21, 0x266d37d6, 0x7dd506f1, 0x03e00973, 0x40bbde36,
    0x34670fa8, 0x4b31ab9e, 0x1cdab618, 0x731f52f5, 0xd158eb4f, 0xc4b9e343, 0xfd8d77dd, 0x3bb93da6,
    0xcc0fd52d, 0xfb5412f8, 0x7fa63360, 0xabe53ad0, 0xe6700f1c, 0x3e24ed0b, 0x5b3dc1ec, 0xa5366795,
    0xad549d15, 0x04ce46d7, 0x237abe76, 0x9c48e0a0, 0x14f07c02, 0x511249b7, 0x229ed6ba, 0xf0a47f78,
    0x29cfffbd, 0x7907ca84, 0x7165f4da, 0x7e9f35da, 0xffd2aa44, 0x8c7452ac, 0x0ed674a7, 0xe261a46a,
    0x0c63152a, 0xef12b7aa, 0xbc615927, 0x724fb118, 0x7551758d, 0x6f81687b, 0x3752f0b3, 0xa14254ed,
    0xecc77271, 0xd331acab, 0x8ef94aec, 0x62e994cd, 0x8b4d9e81, 0x86623730, 0x108a21e8, 0xe8917f0b,
    0x08a9b5d6, 0x7797adf8, 0x11d30431, 0xbecac921, 0x92b35d46, 0x4f430a36, 0x24194022, 0xc5bca65e,
    0x32ec70ba, 0x36aea8cc, 0x9d7bae8b, 0xcf2924d5, 0xf3098a5a, 0xa6396b81, 0xbbde2522, 0xac5c1cb8,
    0x5eb8fe1d, 0x6cb3c697, 0xa9164f83, 0x13c16376, 0x5719224c, 0x25203b35, 0xb53ac0fe, 0xe366a19a,
    0xbdf0b24f, 0xa8fda998, 0x3ad52d71, 0x010896a8, 0x05e6053f, 0x59b0d300, 0x2a99cbcc, 0x465e3d40,
)
BASIS = (
    0xc2db2aa3, 0xe0d33023, 0xa4c30523, 0x2ce36f23, 0x59c6de46, 0xb38dbc8c, 0x027e1c7d, 0x04fc38fa,
    0x09f871f4, 0x13f0e3e8, 0x27e1c7d0, 0x4fc38fa0, 0x9f871f40, 0x5a6b5be5, 0xb4d6b7ca, 0x0cc80af1,
    0x199015e2, 0x33202bc4, 0x66405788, 0xcc80af10, 0xfc643b45, 0x9dad13ef, 0x5e3f42bb, 0xbc7e8576,
    0x1d986f89, 0x3b30df12, 0x7661be24, 0xecc37c48, 0xbce39df5, 0x1ca25e8f, 0x3944bd1e, 0x72897a3c,
)


def _expand(basis):
    words = [0]
    for coefficient in basis:
        words += [word ^ coefficient for word in words]
    return tuple(words)


LOW = _expand(BASIS[:11])
MIDDLE = _expand(BASIS[11:22])
HIGH = _expand(BASIS[22:])


def encode(key: bytes, sequence: bytes, message: bytes) -> bytes:
    """Encode a single operand with a fresh register and the peer's sequence."""
    if len(key) != 32 or len(sequence) != 4 or not 1 <= len(message) <= 251:
        raise ValueError("Invalid CCP encoder input")
    state = [1, 1]
    while len(state) < 17:
        state.append(state[-1] + state[-2])
    constant = 0

    def advance():
        top = state[0]
        product = HIGH[top >> 22] ^ MIDDLE[(top >> 11) & 2047] ^ LOW[top & 2047]
        state.append(product ^ state[15] ^ state[4])
        state.pop(0)

    def tap():
        word = (state[0] + state[16]) & MASK
        word = SBOX[word >> 24] ^ (word & 0xffffff)
        return (((word + state[1] + state[6]) ^ constant) + state[13]) & MASK

    def absorb(data):
        for word, in iter_unpack(">I", data):
            state[15] = (state[15] + word) & MASK
            advance()
            state[4] ^= tap()
        state[15] = (state[15] + len(data)) & MASK
        for _ in range(17):
            advance()
            state[4] ^= tap()

    absorb(key)
    advance()
    constant = tap()
    absorb(sequence)
    output = bytearray()
    while len(output) < len(message):
        advance()
        control = tap()
        for shift in range(0, 32, 2):
            advance()
            mode = (control >> shift) & 3
            if mode == 0:
                continue
            if mode == 1:
                word = tap() ^ CONSTANT
                advance()
            elif mode == 2:
                advance()
                word = tap()
            else:
                word = tap() ^ (MASK ^ CONSTANT)
            offset = len(output)
            output.extend(a ^ b for a, b in zip(message[offset:offset+4], word.to_bytes(4, "big")))
            if len(output) == len(message):
                break
    return bytes(output)
