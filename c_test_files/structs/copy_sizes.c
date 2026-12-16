/* Fixed-size struct assignment, by-value passing, and by-value return across
   small inline copy sizes (1..=64 bytes, covering 8/4/2/1-byte chunks and
   register/stack/sret ABI boundaries) plus 65 bytes (rep movsb fallback),
   checking surrounding bytes in enclosing structs remain untouched. */

#define DEFINE_BLOB(N)                                                         \
    struct blob_##N {                                                          \
        unsigned char b[N];                                                    \
    };                                                                         \
    struct guarded_##N {                                                       \
        unsigned char pre[7];                                                  \
        struct blob_##N mid;                                                   \
        unsigned char post[7];                                                 \
    };                                                                         \
    static struct blob_##N make_##N(unsigned char seed) {                      \
        struct blob_##N v;                                                     \
        for (int i = 0; i < N; i++)                                            \
            v.b[i] = (unsigned char)((seed + (unsigned)i * 29u + 7u) & 0xFFu); \
        return v;                                                              \
    }                                                                          \
    static struct blob_##N bump_##N(struct blob_##N x, unsigned char delta) {  \
        for (int i = 0; i < N; i++)                                            \
            x.b[i] = (unsigned char)((x.b[i] + delta) & 0xFFu);                \
        return x;                                                              \
    }                                                                          \
    static int test_##N(void) {                                                \
        struct blob_##N a = make_##N((unsigned char)(N + 3));                  \
        struct guarded_##N g;                                                  \
        for (int i = 0; i < 7; i++) {                                          \
            g.pre[i] = (unsigned char)(0xA0u + (unsigned)i);                   \
            g.post[i] = (unsigned char)(0xC0u + (unsigned)i);                  \
        }                                                                      \
        for (int i = 0; i < N; i++)                                            \
            g.mid.b[i] = 0x55u;                                                \
        g.mid = a;                                                             \
        for (int i = 0; i < 7; i++) {                                          \
            if (g.pre[i] != (unsigned char)(0xA0u + (unsigned)i))              \
                return 1;                                                      \
            if (g.post[i] != (unsigned char)(0xC0u + (unsigned)i))             \
                return 2;                                                      \
        }                                                                      \
        for (int i = 0; i < N; i++) {                                          \
            if (g.mid.b[i] != a.b[i])                                          \
                return 3;                                                      \
        }                                                                      \
        /* Exact self-assignment must preserve all bytes. */                   \
        g.mid = g.mid;                                                         \
        for (int i = 0; i < N; i++) {                                          \
            if (g.mid.b[i] != a.b[i])                                          \
                return 4;                                                      \
        }                                                                      \
        /* By-value pass and return must not mutate caller's copy. */          \
        struct blob_##N r = bump_##N(a, 11u);                                  \
        for (int i = 0; i < N; i++) {                                          \
            unsigned char orig =                                               \
                (unsigned char)(((unsigned)(N + 3) + (unsigned)i * 29u + 7u) & \
                                0xFFu);                                        \
            if (a.b[i] != orig)                                                \
                return 5;                                                      \
            if (r.b[i] != (unsigned char)((orig + 11u) & 0xFFu))               \
                return 6;                                                      \
        }                                                                      \
        return 0;                                                              \
    }

DEFINE_BLOB(1)
DEFINE_BLOB(2)
DEFINE_BLOB(3)
DEFINE_BLOB(4)
DEFINE_BLOB(5)
DEFINE_BLOB(7)
DEFINE_BLOB(8)
DEFINE_BLOB(9)
DEFINE_BLOB(13)
DEFINE_BLOB(15)
DEFINE_BLOB(16)
DEFINE_BLOB(17)
DEFINE_BLOB(24)
DEFINE_BLOB(31)
DEFINE_BLOB(32)
DEFINE_BLOB(33)
DEFINE_BLOB(63)
DEFINE_BLOB(64)
DEFINE_BLOB(65)

int main(void) {
    if (test_1()) return 1;
    if (test_2()) return 2;
    if (test_3()) return 3;
    if (test_4()) return 4;
    if (test_5()) return 5;
    if (test_7()) return 7;
    if (test_8()) return 8;
    if (test_9()) return 9;
    if (test_13()) return 13;
    if (test_15()) return 15;
    if (test_16()) return 16;
    if (test_17()) return 17;
    if (test_24()) return 24;
    if (test_31()) return 31;
    if (test_32()) return 32;
    if (test_33()) return 33;
    if (test_63()) return 63;
    if (test_64()) return 64;
    if (test_65()) return 65;
    return 0;
}
