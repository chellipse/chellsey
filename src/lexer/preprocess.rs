//! Translation phase 4: the preprocessing driver. Owns the macro table and
//! runs directives + macro expansion over the pp-token stream. The phase 1–3
//! text handling and the tokenizer itself live in `lexer.rs`; the macro
//! machinery (definitions, hide sets, expansion) in `directive.rs`.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow};

use super::{
    CharEnc, HideSet, LexMode, LocationBuiltin, LogicalSource, PPKind, PPToken, Punct, Token,
    TokenKind, TokenizedSource,
    directive::{self, ExpansionLoc as _},
    lex_pp_token,
};
use crate::diagnostic::{SourceId, SourceManager, Span};
use crate::types::{LangMode, Std};

const MAX_INCLUDE_DEPTH: usize = 200;
const MAX_IF_EXPR_DEPTH: usize = 256;

// The built-in system include directory holding this compiler's own
// headers (src/headers/: the freestanding set, plus a <complex.h>
// completing the system one; the system <tgmath.h> runs on
// `__builtin_tgmath`, as gcc's does), searched after `-I`/`-isystem` and
// before the system directories, like gcc's internal include dir. It is a
// sentinel path: no such directory exists on disk.
const BUILTIN_INCLUDE_DIR: &str = "<chellsey-builtin>";

fn builtin_header(name: &str) -> Option<&'static str> {
    Some(match name {
        "stdarg.h" => include_str!("../headers/stdarg.h"),
        "stddef.h" => include_str!("../headers/stddef.h"),
        "stdint.h" => include_str!("../headers/stdint.h"),
        "limits.h" => include_str!("../headers/limits.h"),
        "float.h" => include_str!("../headers/float.h"),
        "stdbool.h" => include_str!("../headers/stdbool.h"),
        "stdalign.h" => include_str!("../headers/stdalign.h"),
        "stdnoreturn.h" => include_str!("../headers/stdnoreturn.h"),
        "iso646.h" => include_str!("../headers/iso646.h"),
        "complex.h" => include_str!("../headers/complex.h"),
        "stdatomic.h" => include_str!("../headers/stdatomic.h"),
        "stdckdint.h" => include_str!("../headers/stdckdint.h"),
        _ => return None,
    })
}

fn is_builtin_path(path: &Path) -> bool {
    path.parent()
        .is_some_and(|p| p == Path::new(BUILTIN_INCLUDE_DIR))
        && path
            .file_name()
            .is_some_and(|name| builtin_header(&name.to_string_lossy()).is_some())
}

// The system include tier after the built-in directory: gcc's
// `C_INCLUDE_PATH`/`CPATH` environment directories, the `-I`/`-isystem`
// directories the reference flags carry in this repo's dev shell
// (`REFCC_FLAGS`, where glibc's headers live under nix), and finally the
// usual Linux defaults.
fn system_include_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for var in ["C_INCLUDE_PATH", "CPATH"] {
        if let Ok(value) = std::env::var(var) {
            dirs.extend(std::env::split_paths(&value));
        }
    }
    if let Ok(flags) = std::env::var("REFCC_FLAGS") {
        let mut toks = flags.split_whitespace().peekable();
        while let Some(tok) = toks.next() {
            let value = |toks: &mut std::iter::Peekable<std::str::SplitWhitespace<'_>>| {
                toks.next().map(PathBuf::from)
            };
            if let Some(dir) = tok.strip_prefix("-I") {
                if dir.is_empty() {
                    if let Some(dir) = value(&mut toks) {
                        dirs.push(dir);
                    }
                } else {
                    dirs.push(PathBuf::from(dir));
                }
            } else if let Some(dir) = tok.strip_prefix("-isystem") {
                if dir.is_empty() {
                    if let Some(dir) = value(&mut toks) {
                        dirs.push(dir);
                    }
                } else {
                    dirs.push(PathBuf::from(dir));
                }
            }
        }
    }
    for dir in [
        "/usr/local/include",
        "/usr/include",
        "/usr/include/x86_64-linux-gnu",
    ] {
        dirs.push(PathBuf::from(dir));
    }
    dirs
}

// N3220 6.10.10.2. `__STDC_VERSION__` follows the language mode
// (`Preprocessor::new`). None of the conditional-feature macros of
// 6.10.8.3 is defined, as in gcc: complex types, variable length arrays
// and atomics (`_Atomic` and <stdatomic.h>) are implemented, so there is
// no `__STDC_NO_COMPLEX__`, `__STDC_NO_VLA__` or `__STDC_NO_ATOMICS__`,
// and no `__STDC_NO_THREADS__`: glibc provides `<threads.h>`.
const PREDEFINED_NUMBERS: &[(&str, &str)] = &[
    ("__HAVE_SPECULATION_SAFE_VALUE", "1"),
    ("__STDC__", "1"),
    ("__STDC_HOSTED__", "1"),
    ("__STDC_EMBED_NOT_FOUND__", "0"),
    ("__STDC_EMBED_FOUND__", "1"),
    ("__STDC_EMBED_EMPTY__", "2"),
    ("__STDC_UTF_16__", "1"),
    ("__STDC_UTF_32__", "1"),
];

// x86-64-linux-gnu (LP64) target macros gcc predefines, as `#define` lines
// run over a built-in source before `-D`/`-U` (so they can be undefined or
// redefined like gcc's). Values match `gcc -dM -E - </dev/null` on that
// target. `__GNUC__` and friends claim gcc 16.2.0, the reference
// compiler's version; glibc's newest-compiler paths were surveyed for constructs
// chellsey lacks before the bump (plans/gnu_version_bump.org in the
// reference checkout). `linux`/`unix` (no leading
// underscores) are GNU-mode only, and `__CHAR8_TYPE__` exists only from
// C23; both are added in `load_root`. The Annex F/G conformance macros
// are the ones glibc's `<stdc-predef.h>` gives gcc, which preincludes it
// (`__GCC_IEC_559_COMPLEX` is gcc's 2, so the header itself, when a glibc
// header includes it, redefines them identically).
// Hosted `<stdc-predef.h>` conformance macros gcc preincludes unless
// `-ffreestanding` is active.
const HOSTED_PREDEF_MACROS: &str = "\
#define __STDC_IEC_559__ 1
#define __STDC_IEC_60559_BFP__ 201404L
#define __STDC_IEC_559_COMPLEX__ 1
#define __STDC_IEC_60559_COMPLEX__ 201404L
#define __STDC_ISO_10646__ 201706L
";

const TARGET_MACROS: &str = "\
#define __GCC_IEC_559_COMPLEX 2
#define __GNUC__ 16
#define __GNUC_MINOR__ 2
#define __GNUC_PATCHLEVEL__ 0
#define __VERSION__ \"16.2.0\"
#define __x86_64__ 1
#define __x86_64 1
#define __amd64__ 1
#define __amd64 1
#define __linux__ 1
#define __linux 1
#define __unix__ 1
#define __unix 1
#define __gnu_linux__ 1
#define __ELF__ 1
#define __LP64__ 1
#define _LP64 1
#define __ORDER_LITTLE_ENDIAN__ 1234
#define __ORDER_BIG_ENDIAN__ 4321
#define __ORDER_PDP_ENDIAN__ 3412
#define __BYTE_ORDER__ __ORDER_LITTLE_ENDIAN__
#define __FLOAT_WORD_ORDER__ __ORDER_LITTLE_ENDIAN__
#define __SIZE_TYPE__ long unsigned int
#define __PTRDIFF_TYPE__ long int
#define __WCHAR_TYPE__ int
#define __WINT_TYPE__ unsigned int
#define __INTMAX_TYPE__ long int
#define __UINTMAX_TYPE__ long unsigned int
#define __INTPTR_TYPE__ long int
#define __UINTPTR_TYPE__ long unsigned int
#define __CHAR16_TYPE__ short unsigned int
#define __CHAR32_TYPE__ unsigned int
#define __SIG_ATOMIC_TYPE__ int
#define __INT8_TYPE__ signed char
#define __INT16_TYPE__ short int
#define __INT32_TYPE__ int
#define __INT64_TYPE__ long int
#define __UINT8_TYPE__ unsigned char
#define __UINT16_TYPE__ short unsigned int
#define __UINT32_TYPE__ unsigned int
#define __UINT64_TYPE__ long unsigned int
#define __INT_LEAST8_TYPE__ signed char
#define __INT_LEAST16_TYPE__ short int
#define __INT_LEAST32_TYPE__ int
#define __INT_LEAST64_TYPE__ long int
#define __UINT_LEAST8_TYPE__ unsigned char
#define __UINT_LEAST16_TYPE__ short unsigned int
#define __UINT_LEAST32_TYPE__ unsigned int
#define __UINT_LEAST64_TYPE__ long unsigned int
#define __INT_FAST8_TYPE__ signed char
#define __INT_FAST16_TYPE__ long int
#define __INT_FAST32_TYPE__ long int
#define __INT_FAST64_TYPE__ long int
#define __UINT_FAST8_TYPE__ unsigned char
#define __UINT_FAST16_TYPE__ long unsigned int
#define __UINT_FAST32_TYPE__ long unsigned int
#define __UINT_FAST64_TYPE__ long unsigned int
#define __CHAR_BIT__ 8
#define __SCHAR_MAX__ 0x7f
#define __SCHAR_WIDTH__ 8
#define __SHRT_MAX__ 0x7fff
#define __SHRT_WIDTH__ 16
#define __INT_MAX__ 0x7fffffff
#define __INT_WIDTH__ 32
#define __LONG_MAX__ 0x7fffffffffffffffL
#define __LONG_WIDTH__ 64
#define __LONG_LONG_MAX__ 0x7fffffffffffffffLL
#define __LONG_LONG_WIDTH__ 64
#define __WCHAR_MAX__ 0x7fffffff
#define __WCHAR_MIN__ (-__WCHAR_MAX__ - 1)
#define __WCHAR_WIDTH__ 32
#define __WINT_MAX__ 0xffffffffU
#define __WINT_MIN__ 0U
#define __WINT_WIDTH__ 32
#define __SIZE_MAX__ 0xffffffffffffffffUL
#define __SIZE_WIDTH__ 64
#define __PTRDIFF_MAX__ 0x7fffffffffffffffL
#define __PTRDIFF_WIDTH__ 64
#define __INTMAX_MAX__ 0x7fffffffffffffffL
#define __INTMAX_WIDTH__ 64
#define __UINTMAX_MAX__ 0xffffffffffffffffUL
#define __INTPTR_MAX__ 0x7fffffffffffffffL
#define __INTPTR_WIDTH__ 64
#define __UINTPTR_MAX__ 0xffffffffffffffffUL
#define __SIG_ATOMIC_MAX__ 0x7fffffff
#define __SIG_ATOMIC_MIN__ (-__SIG_ATOMIC_MAX__ - 1)
#define __SIG_ATOMIC_WIDTH__ 32
#define __INT8_MAX__ 0x7f
#define __INT16_MAX__ 0x7fff
#define __INT32_MAX__ 0x7fffffff
#define __INT64_MAX__ 0x7fffffffffffffffL
#define __UINT8_MAX__ 0xff
#define __UINT16_MAX__ 0xffff
#define __UINT32_MAX__ 0xffffffffU
#define __UINT64_MAX__ 0xffffffffffffffffUL
#define __INT_LEAST8_MAX__ 0x7f
#define __INT_LEAST8_WIDTH__ 8
#define __INT_LEAST16_MAX__ 0x7fff
#define __INT_LEAST16_WIDTH__ 16
#define __INT_LEAST32_MAX__ 0x7fffffff
#define __INT_LEAST32_WIDTH__ 32
#define __INT_LEAST64_MAX__ 0x7fffffffffffffffL
#define __INT_LEAST64_WIDTH__ 64
#define __UINT_LEAST8_MAX__ 0xff
#define __UINT_LEAST16_MAX__ 0xffff
#define __UINT_LEAST32_MAX__ 0xffffffffU
#define __UINT_LEAST64_MAX__ 0xffffffffffffffffUL
#define __INT_FAST8_MAX__ 0x7f
#define __INT_FAST8_WIDTH__ 8
#define __INT_FAST16_MAX__ 0x7fffffffffffffffL
#define __INT_FAST16_WIDTH__ 64
#define __INT_FAST32_MAX__ 0x7fffffffffffffffL
#define __INT_FAST32_WIDTH__ 64
#define __INT_FAST64_MAX__ 0x7fffffffffffffffL
#define __INT_FAST64_WIDTH__ 64
#define __UINT_FAST8_MAX__ 0xff
#define __UINT_FAST16_MAX__ 0xffffffffffffffffUL
#define __UINT_FAST32_MAX__ 0xffffffffffffffffUL
#define __UINT_FAST64_MAX__ 0xffffffffffffffffUL
#define __INT8_C(c) c
#define __INT16_C(c) c
#define __INT32_C(c) c
#define __INT64_C(c) c ## L
#define __UINT8_C(c) c
#define __UINT16_C(c) c
#define __UINT32_C(c) c ## U
#define __UINT64_C(c) c ## UL
#define __INTMAX_C(c) c ## L
#define __UINTMAX_C(c) c ## UL
#define __SIZEOF_SHORT__ 2
#define __SIZEOF_INT__ 4
#define __SIZEOF_LONG__ 8
#define __SIZEOF_LONG_LONG__ 8
#define __SIZEOF_INT128__ 16
#define __BITINT_MAXWIDTH__ 128
#define __SIZEOF_FLOAT__ 4
#define __SIZEOF_DOUBLE__ 8
#define __SIZEOF_LONG_DOUBLE__ 16
#define __SIZEOF_FLOAT80__ 16
#define __SIZEOF_FLOAT128__ 16
#define __SIZEOF_POINTER__ 8
#define __SIZEOF_SIZE_T__ 8
#define __SIZEOF_PTRDIFF_T__ 8
#define __SIZEOF_WCHAR_T__ 4
#define __SIZEOF_WINT_T__ 4
#define __ATOMIC_RELAXED 0
#define __ATOMIC_CONSUME 1
#define __ATOMIC_ACQUIRE 2
#define __ATOMIC_RELEASE 3
#define __ATOMIC_ACQ_REL 4
#define __ATOMIC_SEQ_CST 5
#define __ATOMIC_HLE_ACQUIRE 65536
#define __ATOMIC_HLE_RELEASE 131072
#define __GCC_ATOMIC_BOOL_LOCK_FREE 2
#define __GCC_ATOMIC_CHAR_LOCK_FREE 2
#define __GCC_ATOMIC_CHAR16_T_LOCK_FREE 2
#define __GCC_ATOMIC_CHAR32_T_LOCK_FREE 2
#define __GCC_ATOMIC_WCHAR_T_LOCK_FREE 2
#define __GCC_ATOMIC_SHORT_LOCK_FREE 2
#define __GCC_ATOMIC_INT_LOCK_FREE 2
#define __GCC_ATOMIC_LONG_LOCK_FREE 2
#define __GCC_ATOMIC_LLONG_LOCK_FREE 2
#define __GCC_ATOMIC_POINTER_LOCK_FREE 2
#define __GCC_ATOMIC_TEST_AND_SET_TRUEVAL 1
#define __FLT_RADIX__ 2
#define __FLT_EVAL_METHOD__ 0
#define __FLT_MAX__ 3.40282346638528859811704183484516925e+38F
#define __FLT_NORM_MAX__ 3.40282346638528859811704183484516925e+38F
#define __FLT_MIN__ 1.17549435082228750796873653722224568e-38F
#define __FLT_DENORM_MIN__ 1.40129846432481707092372958328991613e-45F
#define __FLT_EPSILON__ 1.19209289550781250000000000000000000e-7F
#define __FLT_MANT_DIG__ 24
#define __FLT_MAX_EXP__ 128
#define __FLT_MIN_EXP__ (-125)
#define __FLT_MAX_10_EXP__ 38
#define __FLT_MIN_10_EXP__ (-37)
#define __FLT_DIG__ 6
#define __FLT_DECIMAL_DIG__ 9
#define __FLT_HAS_DENORM__ 1
#define __FLT_HAS_INFINITY__ 1
#define __FLT_HAS_QUIET_NAN__ 1
#define __FLT_IS_IEC_60559__ 1
#define __DBL_MAX__ ((double)1.79769313486231570814527423731704357e+308L)
#define __DBL_NORM_MAX__ ((double)1.79769313486231570814527423731704357e+308L)
#define __DBL_MIN__ ((double)2.22507385850720138309023271733240406e-308L)
#define __DBL_DENORM_MIN__ ((double)4.94065645841246544176568792868221372e-324L)
#define __DBL_EPSILON__ ((double)2.22044604925031308084726333618164062e-16L)
#define __DBL_MANT_DIG__ 53
#define __DBL_MAX_EXP__ 1024
#define __DBL_MIN_EXP__ (-1021)
#define __DBL_MAX_10_EXP__ 308
#define __DBL_MIN_10_EXP__ (-307)
#define __DBL_DIG__ 15
#define __DBL_DECIMAL_DIG__ 17
#define __DBL_HAS_DENORM__ 1
#define __DBL_HAS_INFINITY__ 1
#define __DBL_HAS_QUIET_NAN__ 1
#define __DBL_IS_IEC_60559__ 1
#define __LDBL_MAX__ 1.18973149535723176502126385303097021e+4932L
#define __LDBL_NORM_MAX__ 1.18973149535723176502126385303097021e+4932L
#define __LDBL_MIN__ 3.36210314311209350626267781732175260e-4932L
#define __LDBL_DENORM_MIN__ 3.64519953188247460252840593361941982e-4951L
#define __LDBL_EPSILON__ 1.08420217248550443400745280086994171e-19L
#define __LDBL_MANT_DIG__ 64
#define __LDBL_MAX_EXP__ 16384
#define __LDBL_MIN_EXP__ (-16381)
#define __LDBL_MAX_10_EXP__ 4932
#define __LDBL_MIN_10_EXP__ (-4931)
#define __LDBL_DIG__ 18
#define __LDBL_DECIMAL_DIG__ 21
#define __LDBL_HAS_DENORM__ 1
#define __LDBL_HAS_INFINITY__ 1
#define __LDBL_HAS_QUIET_NAN__ 1
#define __LDBL_IS_IEC_60559__ 1
#define __FLT32_MAX__ 3.40282346638528859811704183484516925e+38F32
#define __FLT32_NORM_MAX__ 3.40282346638528859811704183484516925e+38F32
#define __FLT32_MIN__ 1.17549435082228750796873653722224568e-38F32
#define __FLT32_DENORM_MIN__ 1.40129846432481707092372958328991613e-45F32
#define __FLT32_EPSILON__ 1.19209289550781250000000000000000000e-7F32
#define __FLT32_MANT_DIG__ 24
#define __FLT32_MAX_EXP__ 128
#define __FLT32_MIN_EXP__ (-125)
#define __FLT32_MAX_10_EXP__ 38
#define __FLT32_MIN_10_EXP__ (-37)
#define __FLT32_DIG__ 6
#define __FLT32_DECIMAL_DIG__ 9
#define __FLT32_HAS_DENORM__ 1
#define __FLT32_HAS_INFINITY__ 1
#define __FLT32_HAS_QUIET_NAN__ 1
#define __FLT32_IS_IEC_60559__ 1
#define __FLT64_MAX__ 1.79769313486231570814527423731704357e+308F64
#define __FLT64_NORM_MAX__ 1.79769313486231570814527423731704357e+308F64
#define __FLT64_MIN__ 2.22507385850720138309023271733240406e-308F64
#define __FLT64_DENORM_MIN__ 4.94065645841246544176568792868221372e-324F64
#define __FLT64_EPSILON__ 2.22044604925031308084726333618164062e-16F64
#define __FLT64_MANT_DIG__ 53
#define __FLT64_MAX_EXP__ 1024
#define __FLT64_MIN_EXP__ (-1021)
#define __FLT64_MAX_10_EXP__ 308
#define __FLT64_MIN_10_EXP__ (-307)
#define __FLT64_DIG__ 15
#define __FLT64_DECIMAL_DIG__ 17
#define __FLT64_HAS_DENORM__ 1
#define __FLT64_HAS_INFINITY__ 1
#define __FLT64_HAS_QUIET_NAN__ 1
#define __FLT64_IS_IEC_60559__ 1
#define __FLT32X_MAX__ 1.79769313486231570814527423731704357e+308F32x
#define __FLT32X_NORM_MAX__ 1.79769313486231570814527423731704357e+308F32x
#define __FLT32X_MIN__ 2.22507385850720138309023271733240406e-308F32x
#define __FLT32X_DENORM_MIN__ 4.94065645841246544176568792868221372e-324F32x
#define __FLT32X_EPSILON__ 2.22044604925031308084726333618164062e-16F32x
#define __FLT32X_MANT_DIG__ 53
#define __FLT32X_MAX_EXP__ 1024
#define __FLT32X_MIN_EXP__ (-1021)
#define __FLT32X_MAX_10_EXP__ 308
#define __FLT32X_MIN_10_EXP__ (-307)
#define __FLT32X_DIG__ 15
#define __FLT32X_DECIMAL_DIG__ 17
#define __FLT32X_HAS_DENORM__ 1
#define __FLT32X_HAS_INFINITY__ 1
#define __FLT32X_HAS_QUIET_NAN__ 1
#define __FLT32X_IS_IEC_60559__ 1
#define __FLT64X_MAX__ 1.18973149535723176502126385303097021e+4932F64x
#define __FLT64X_NORM_MAX__ 1.18973149535723176502126385303097021e+4932F64x
#define __FLT64X_MIN__ 3.36210314311209350626267781732175260e-4932F64x
#define __FLT64X_DENORM_MIN__ 3.64519953188247460252840593361941982e-4951F64x
#define __FLT64X_EPSILON__ 1.08420217248550443400745280086994171e-19F64x
#define __FLT64X_MANT_DIG__ 64
#define __FLT64X_MAX_EXP__ 16384
#define __FLT64X_MIN_EXP__ (-16381)
#define __FLT64X_MAX_10_EXP__ 4932
#define __FLT64X_MIN_10_EXP__ (-4931)
#define __FLT64X_DIG__ 18
#define __FLT64X_DECIMAL_DIG__ 21
#define __FLT64X_HAS_DENORM__ 1
#define __FLT64X_HAS_INFINITY__ 1
#define __FLT64X_HAS_QUIET_NAN__ 1
#define __FLT64X_IS_IEC_60559__ 1
#define __FLT16_MAX__ 6.55040000000000000000000000000000000e+4F16
#define __FLT16_NORM_MAX__ 6.55040000000000000000000000000000000e+4F16
#define __FLT16_MIN__ 6.10351562500000000000000000000000000e-5F16
#define __FLT16_DENORM_MIN__ 5.96046447753906250000000000000000000e-8F16
#define __FLT16_EPSILON__ 9.76562500000000000000000000000000000e-4F16
#define __FLT16_MANT_DIG__ 11
#define __FLT16_MAX_EXP__ 16
#define __FLT16_MIN_EXP__ (-13)
#define __FLT16_MAX_10_EXP__ 4
#define __FLT16_MIN_10_EXP__ (-4)
#define __FLT16_DIG__ 3
#define __FLT16_DECIMAL_DIG__ 5
#define __FLT16_HAS_DENORM__ 1
#define __FLT16_HAS_INFINITY__ 1
#define __FLT16_HAS_QUIET_NAN__ 1
#define __FLT16_IS_IEC_60559__ 1
#define __FLT128_MAX__ 1.18973149535723176508575932662800702e+4932F128
#define __FLT128_NORM_MAX__ 1.18973149535723176508575932662800702e+4932F128
#define __FLT128_MIN__ 3.36210314311209350626267781732175260e-4932F128
#define __FLT128_DENORM_MIN__ 6.47517511943802511092443895822764655e-4966F128
#define __FLT128_EPSILON__ 1.92592994438723585305597794258492732e-34F128
#define __FLT128_MANT_DIG__ 113
#define __FLT128_MAX_EXP__ 16384
#define __FLT128_MIN_EXP__ (-16381)
#define __FLT128_MAX_10_EXP__ 4932
#define __FLT128_MIN_10_EXP__ (-4931)
#define __FLT128_DIG__ 33
#define __FLT128_DECIMAL_DIG__ 36
#define __FLT128_HAS_DENORM__ 1
#define __FLT128_HAS_INFINITY__ 1
#define __FLT128_HAS_QUIET_NAN__ 1
#define __FLT128_IS_IEC_60559__ 1
#define __DECIMAL_DIG__ 21
#define __BIGGEST_ALIGNMENT__ 16
#define __code_model_small__ 1
#define __FLT_EVAL_METHOD_TS_18661_3__ 0
#define __FXSR__ 1
#define __GCC_ASM_FLAG_OUTPUTS__ 1
#define __GCC_CONSTRUCTIVE_SIZE 64
#define __GCC_DESTRUCTIVE_SIZE 64
#define __GCC_HAVE_DWARF2_CFI_ASM 1
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_1 1
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_2 1
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_4 1
#define __GCC_HAVE_SYNC_COMPARE_AND_SWAP_8 1
#define __GCC_IEC_559 2
#define __GNUC_EXECUTION_CHARSET_NAME \"UTF-8\"
#define __GNUC_WIDE_EXECUTION_CHARSET_NAME \"UTF-32LE\"
#define __GXX_ABI_VERSION 1021
#define __k8 1
#define __k8__ 1
#define __MMX__ 1
#define __MMX_WITH_SSE__ 1
#define __SEG_FS 1
#define __SEG_GS 1
#define __SSE__ 1
#define __SSE2__ 1
#define __SSE2_MATH__ 1
#define __SSE_MATH__ 1
#define __USER_LABEL_PREFIX__
#define __REGISTER_PREFIX__
";

// gcc's GNU-mode-only spellings without leading underscores (plus the C23
// `__CHAR8_TYPE__`): appended to the built-in source in GNU (or C23) modes.
const TARGET_MACROS_GNU: &str = "#define linux 1\n#define unix 1\n";

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

// Howard Hinnant's civil-from-days algorithm: days since 1970-01-01 to (y, m, d).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

// N3220 6.10.10.2p1: `__DATE__` ("Mmm dd yyyy") and `__TIME__` ("hh:mm:ss"),
// fixed once per translation unit.
fn format_date_time(secs_since_epoch: u64) -> (String, String) {
    let days = (secs_since_epoch / 86_400) as i64;
    let secs_of_day = secs_since_epoch % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;
    let date = format!("\"{} {:2} {:04}\"", MONTHS[(month - 1) as usize], day, year);
    let time = format!("\"{hour:02}:{min:02}:{sec:02}\"");
    (date, time)
}

fn format_diagnostic(name: &PPToken, rest: &[PPToken]) -> String {
    format!(
        "#{} {}",
        name.text,
        rest.iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    )
}

fn quote_file_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

// N3220 6.10.9p1: destringize a string literal's spelling: drop any encoding
// prefix and the quotes, and unescape `\"` and `\\`.
fn destringize(literal: &str) -> String {
    let body = literal
        .split_once('"')
        .and_then(|(_, rest)| rest.strip_suffix('"'))
        .unwrap_or_default();
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        match chars.next_if(|&next| ch == '\\' && matches!(next, '"' | '\\')) {
            Some(escaped) => out.push(escaped),
            None => out.push(ch),
        }
    }
    out
}

// N3220 6.10p1: a preprocessing file is a sequence of directive lines and text
// lines. Because classification happens on phase-3 lines before macro
// expansion, a `#` produced by expansion can never be treated as a directive
// (6.10.5.5p3).
enum Line<'t> {
    Directive { tokens: &'t [PPToken], eol_phys: usize },
    Text(&'t [PPToken]),
}

struct LineCursor<'t> {
    source: &'t TokenizedSource,
    next_idx: usize,
}

impl<'t> LineCursor<'t> {
    fn new(source: &'t TokenizedSource) -> Self {
        Self { source, next_idx: 0 }
    }

    fn peek(&self) -> Option<Line<'t>> {
        let logical = self.source.line(self.next_idx)?;
        let (first, tail) = logical
            .tokens
            .split_first()
            .expect("TokenizedSource only records non-empty logical lines");
        Some(if first.is_punct(Punct::Hash) {
            Line::Directive { tokens: tail, eol_phys: logical.eol_phys }
        } else {
            Line::Text(logical.tokens)
        })
    }

    fn next(&mut self) -> Option<Line<'t>> {
        let line = self.peek()?;
        self.next_idx += 1;
        Some(line)
    }
}

impl directive::TokenSource for LineCursor<'_> {
    // Pull the next line only if it is a text line; directives terminate a
    // multiline function-like macro lookahead instead of being swallowed.
    fn next_tokens(&mut self) -> directive::MoreTokens<'_> {
        match self.peek() {
            Some(Line::Text(tokens)) => {
                self.next_idx += 1;
                directive::MoreTokens::Tokens(tokens)
            }
            Some(Line::Directive { .. }) => directive::MoreTokens::Directive,
            None => directive::MoreTokens::End,
        }
    }

    fn take_directive(&mut self) -> Option<(Vec<PPToken>, usize)> {
        match self.peek() {
            Some(Line::Directive { tokens, eol_phys }) => {
                self.next_idx += 1;
                Some((tokens.to_vec(), eol_phys))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Condition {
    Expression,
    Defined,
    NotDefined,
}

#[derive(Clone, Copy)]
enum Conditional {
    If(Condition),
    Elif(Condition),
    Else,
    Endif,
}

enum Directive<'t> {
    Conditional { kind: Conditional, name: &'t PPToken, rest: &'t [PPToken] },
    Define { name: &'t PPToken, rest: &'t [PPToken] },
    Undef { name: &'t PPToken, rest: &'t [PPToken] },
    Include { name: &'t PPToken, rest: &'t [PPToken], eol_phys: usize },
    Embed { name: &'t PPToken, rest: &'t [PPToken] },
    Line { name: &'t PPToken, rest: &'t [PPToken], eol_phys: usize },
    Error { name: &'t PPToken, rest: &'t [PPToken] },
    Warning { name: &'t PPToken, rest: &'t [PPToken] },
    Pragma { name: &'t PPToken, rest: &'t [PPToken] },
    Null,
    Unknown(&'t PPToken),
}

impl<'t> Directive<'t> {
    fn parse(tokens: &'t [PPToken], eol_phys: usize, mode: LangMode) -> Self {
        let Some((name, rest)) = tokens.split_first() else {
            return Self::Null;
        };
        if name.kind != PPKind::Ident {
            return Self::Unknown(name);
        }
        match name.text.as_str() {
            // C23 directives that gcc's GNU modes also accept earlier; in
            // strict C11/C17 they are unknown, so a skipped group ignores them
            "elifdef" | "elifndef" if mode.std < Std::C23 && !mode.gnu => Self::Unknown(name),
            "if" => Self::Conditional { kind: Conditional::If(Condition::Expression), name, rest },
            "ifdef" => Self::Conditional { kind: Conditional::If(Condition::Defined), name, rest },
            "ifndef" => {
                Self::Conditional { kind: Conditional::If(Condition::NotDefined), name, rest }
            }
            "elif" => {
                Self::Conditional { kind: Conditional::Elif(Condition::Expression), name, rest }
            }
            "elifdef" => {
                Self::Conditional { kind: Conditional::Elif(Condition::Defined), name, rest }
            }
            "elifndef" => {
                Self::Conditional { kind: Conditional::Elif(Condition::NotDefined), name, rest }
            }
            "else" => Self::Conditional { kind: Conditional::Else, name, rest },
            "endif" => Self::Conditional { kind: Conditional::Endif, name, rest },
            "define" => Self::Define { name, rest },
            "undef" => Self::Undef { name, rest },
            "include" | "include_next" => Self::Include { name, rest, eol_phys },
            "embed" => Self::Embed { name, rest },
            "line" => Self::Line { name, rest, eol_phys },
            "error" => Self::Error { name, rest },
            "warning" => Self::Warning { name, rest },
            "pragma" => Self::Pragma { name, rest },
            _ => Self::Unknown(name),
        }
    }
}

// N3220 6.10.2: an active branch has necessarily been taken; an enclosing
// skipped group cannot acquire an active branch. Else closes branch selection.
#[derive(Clone, Copy)]
enum Branch {
    Suppressed,
    Seeking,
    Active,
    Taken,
    Else(bool),
}

impl Branch {
    fn active(self) -> bool {
        matches!(self, Self::Active | Self::Else(true))
    }
}

struct Cond {
    branch: Branch,
    span: Span,
}

// Per-file conditional nesting state (N3220 6.10.2): groups must balance
// within the source file that opened them.
struct CondStack(Vec<Cond>);

impl CondStack {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn depth(&self) -> usize {
        self.0.len()
    }

    fn is_active(&self) -> bool {
        self.0.last().is_none_or(|c| c.branch.active())
    }

    fn enclosing_active(&self) -> bool {
        self.0.iter().rev().nth(1).is_none_or(|c| c.branch.active())
    }

    fn step(
        &mut self,
        kind: Conditional,
        name: &PPToken,
        rest: &[PPToken],
        eval: impl FnOnce(Condition) -> Result<bool>,
    ) -> Result<()> {
        let enclosing_active = self.enclosing_active();
        match kind {
            Conditional::If(condition) => {
                let branch = if !self.is_active() {
                    Branch::Suppressed
                } else if eval(condition)? {
                    Branch::Active
                } else {
                    Branch::Seeking
                };
                self.0.push(Cond { branch, span: name.span.clone() });
            }
            Conditional::Elif(condition) => {
                let Some(c) = self.0.last_mut() else {
                    return Err(name.err(format!("`#{}` without `#if`", name.text)).into());
                };
                c.branch = match c.branch {
                    Branch::Else(_) => {
                        return Err(name.err(format!("`#{}` after `#else`", name.text)).into());
                    }
                    Branch::Seeking => {
                        if eval(condition)? {
                            Branch::Active
                        } else {
                            Branch::Seeking
                        }
                    }
                    Branch::Active | Branch::Taken => Branch::Taken,
                    Branch::Suppressed => Branch::Suppressed,
                };
            }
            Conditional::Else => {
                let Some(c) = self.0.last_mut() else {
                    return Err(name.err("`#else` without `#if`").into());
                };
                if matches!(c.branch, Branch::Else(_)) {
                    return Err(name.err("duplicate `#else`").into());
                }
                if enclosing_active && let Some(extra) = rest.first() {
                    return Err(extra.err("extra tokens after `#else`").into());
                }
                c.branch = Branch::Else(matches!(c.branch, Branch::Seeking));
            }
            Conditional::Endif => {
                if self.0.pop().is_none() {
                    return Err(name.err("`#endif` without `#if`").into());
                }
                if enclosing_active && let Some(extra) = rest.first() {
                    return Err(extra.err("extra tokens after `#endif`").into());
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        if let Some(c) = self.0.last() {
            return Err(c
                .span
                .clone()
                .into_error(anyhow!("unterminated conditional directive"))
                .into());
        }
        Ok(())
    }
}

// Extract the single guard macro name from an opening `#ifndef X`,
// `#if !defined X`, or `#if !defined(X)` directive.
fn guard_macro_name<'t>(dir: &Directive<'t>) -> Option<&'t str> {
    match dir {
        Directive::Conditional {
            kind: Conditional::If(Condition::NotDefined),
            rest: [PPToken { kind: PPKind::Ident, text, .. }],
            ..
        } => Some(text.as_str()),
        Directive::Conditional { kind: Conditional::If(Condition::Expression), rest, .. } => {
            match rest {
                [bang, def, ident]
                    if bang.is_punct(Punct::Bang)
                        && def.kind == PPKind::Ident
                        && def.text == "defined"
                        && ident.kind == PPKind::Ident
                        && ident.text != "defined" =>
                {
                    Some(ident.text.as_str())
                }
                [bang, def, lp, ident, rp]
                    if bang.is_punct(Punct::Bang)
                        && def.kind == PPKind::Ident
                        && def.text == "defined"
                        && lp.is_punct(Punct::LParen)
                        && ident.kind == PPKind::Ident
                        && ident.text != "defined"
                        && rp.is_punct(Punct::RParen) =>
                {
                    Some(ident.text.as_str())
                }
                _ => None,
            }
        }
        _ => None,
    }
}

// Per-file state machine for the multiple-include optimisation: checks whether
// the entire file (ignoring whitespace and comments, already stripped in phase
// 3) is enclosed by a single `#ifndef X ... #endif` (or `#if !defined(X)`) with
// no `#else`/`#elif` on that outermost conditional and no lines outside it.
enum GuardState {
    Start,
    Open { guard: String },
    Closed { guard: String },
    Disqualified,
}

impl GuardState {
    fn on_text(&mut self, cond_depth: usize) {
        if cond_depth == 0 {
            *self = Self::Disqualified;
        }
    }

    fn on_directive(&mut self, cond_depth: usize, dir: &Directive<'_>) {
        match self {
            Self::Disqualified => {}
            Self::Closed { .. } => {
                *self = Self::Disqualified;
            }
            Self::Start => {
                *self = match guard_macro_name(dir) {
                    Some(guard) => Self::Open { guard: guard.to_owned() },
                    None => Self::Disqualified,
                };
            }
            Self::Open { guard } => {
                if cond_depth == 1 {
                    match dir {
                        Directive::Conditional {
                            kind: Conditional::Elif(_) | Conditional::Else,
                            ..
                        } => {
                            *self = Self::Disqualified;
                        }
                        Directive::Conditional { kind: Conditional::Endif, rest, .. } => {
                            if rest.is_empty() {
                                let guard = std::mem::take(guard);
                                *self = Self::Closed { guard };
                            } else {
                                *self = Self::Disqualified;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn finish(self) -> Option<String> {
        match self {
            Self::Closed { guard } => Some(guard),
            _ => None,
        }
    }
}

// Per-file presumed line and file name for `#line`, `__LINE__`, and `__FILE__`
// (N3220 6.10.6, 6.10.10.1). Physical locations stay owned by `SourceManager`.
#[derive(Clone)]
struct PresumedLocation<'a> {
    sm: &'a SourceManager,
    src: SourceId,
    mode: LangMode,
    line_offset: i64,
    file: String,
}

impl<'a> PresumedLocation<'a> {
    fn for_source(sm: &'a SourceManager, src: SourceId, mode: LangMode) -> Self {
        Self {
            sm,
            src,
            mode,
            line_offset: 0,
            file: quote_file_name(sm.path(src)),
        }
    }

    fn apply_line(&mut self, eol_phys: usize, new_line: u32, new_file: Option<String>) {
        let next_phys = self.sm.line_of_offset(self.src, eol_phys) as i64 + 1;
        self.line_offset = new_line as i64 - next_phys;
        if let Some(file) = new_file {
            self.file = file;
        }
    }

    // The presumed number of the line after the one ending at `eol_phys`.
    fn next_line(&self, eol_phys: usize) -> u64 {
        let next_phys = self.sm.line_of_offset(self.src, eol_phys) as i64 + 1;
        u64::try_from(next_phys + self.line_offset).unwrap_or(1)
    }
}

impl directive::ExpansionLoc for PresumedLocation<'_> {
    fn line(&self, span: &Span) -> u64 {
        let phys = self.sm.line_of_start(span) as i64;
        u64::try_from(phys + self.line_offset).unwrap_or(1)
    }

    fn file(&self) -> &str {
        &self.file
    }

    fn mode(&self) -> LangMode {
        self.mode
    }
}

pub struct Preprocessor<'a> {
    sm: &'a SourceManager,
    mode: LangMode,
    optimization: OptimizationLevel,
    // `-fPIC`/`-fPIE` level (gcc): `(is_pie, level)` with level 1 for
    // the lowercase spellings and 2 for the uppercase ones.
    pic: Option<(bool, u8)>,
    freestanding: bool,
    diag: crate::diagnostic::DiagOptions,
    // N3220 6.10.3: included definitions remain visible in the includer.
    macros: directive::Macros,
    // Saved macro states for `#pragma push_macro` / `#pragma pop_macro`
    // (`None` records that the macro was undefined when pushed).
    macro_stacks: HashMap<String, Vec<Option<directive::MacroDef>>>,
    loaded: HashMap<PathBuf, SourceId>,
    // Phase-3 tokenization cache keyed by SourceId: headers included multiple
    // times are tokenized once and shared via `Rc` without cloning tokens.
    tokenized: HashMap<SourceId, Rc<TokenizedSource>>,
    // Canonical paths of files that contained `#pragma once` (gcc
    // extension): later inclusions of the same file are skipped.
    once_files: HashSet<PathBuf>,
    // Multiple-include optimisation: maps a file's SourceId to the macro name
    // guarding its entire content (`#ifndef X ... #endif` or `#if !defined(X)`).
    include_guards: HashMap<SourceId, String>,
    // `-E` only: what the printer needs besides the tokens, keyed by the
    // output index it precedes. `None` on the compile path.
    events: Option<Vec<(usize, PrintEvent<'a>)>>,
    // The compile path only: gcc's `#pragma pack` state, which the
    // compiler proper (not the preprocessor) obeys, so `-E` leaves the
    // pragma to print and judges none of it.
    pack: Option<PackPragmas>,
    visibility: Option<VisibilityPragmas>,
    fenv_access: Vec<(usize, bool, Span)>,
    location_builtins: Vec<(usize, LocationBuiltin)>,
    // gcc's include search chain: the `-iquote` directories, then from
    // `angle_start` on those `<...>` names search (`-I`, `-isystem`, the
    // standard directory, `-idirafter`).
    search: Vec<PathBuf>,
    angle_start: usize,
    // The chain index each file was found at, where `#include_next` resumes.
    found_in: HashMap<SourceId, usize>,
    command_line: Vec<MacroOption>,
    forced_includes: Vec<PathBuf>,
    // A source inside `<built-in>` serves as the includer anchor when the
    // `-include` files are searched for as quoted names.
    root_anchor: Option<SourceId>,
}

/// Preprocessor settings from the command line, including search directories,
/// optimization level, and `-D`/`-U` in command-line order.
#[derive(Debug, Clone, Default)]
pub struct PPOptions {
    pub iquote: Vec<PathBuf>,
    pub include: Vec<PathBuf>,
    pub isystem: Vec<PathBuf>,
    pub idirafter: Vec<PathBuf>,
    pub macros: Vec<MacroOption>,
    // `-include file`: files processed, as if by `#include "file"`, before
    // the main source (gcc's forced includes), in command-line order.
    pub forced_includes: Vec<PathBuf>,
    pub optimization: OptimizationLevel,
    pub pic: Option<(bool, u8)>,
    pub freestanding: bool,
    pub diag: crate::diagnostic::DiagOptions,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OptimizationLevel {
    #[default]
    Disabled,
    Enabled,
    Speed,
    Size,
}

#[derive(Debug, Clone)]
pub enum MacroOption {
    Define(String),
    Undef(String),
}

impl MacroOption {
    // The directive line gcc runs for the option: `-DNAME` defines NAME as
    // 1, `-DNAME=VALUE` (or `-D'F(x)=x'`) as VALUE, up to any new-line.
    fn directive(&self) -> String {
        let first_line = |s: &str| s.lines().next().unwrap_or_default().to_owned();
        match self {
            Self::Define(def) => match def.split_once('=') {
                Some((name, value)) => format!("#define {name} {}\n", first_line(value)),
                None => format!("#define {} 1\n", first_line(def)),
            },
            Self::Undef(name) => format!("#undef {}\n", first_line(name)),
        }
    }
}

/// Translation phase 4's result on the compile path: the pp-tokens, the
/// root file's end, and each `#pragma pack` change as the output index it
/// takes effect at and the maximum member alignment from there on (`None`:
/// natural alignment).
#[derive(Debug)]
pub struct PPOutput {
    pub tokens: Vec<PPToken>,
    pub eof: Span,
    pub pack: Vec<(usize, Option<u64>)>,
    pub visibility: Vec<(usize, Option<crate::types::Visibility>)>,
    pub fenv_access: Vec<(usize, bool, Span)>,
    pub location_builtins: Vec<(usize, LocationBuiltin)>,
}

// gcc's `#pragma GCC visibility push(...)` / `pop` stack.
#[derive(Default)]
struct VisibilityPragmas {
    stack: Vec<crate::types::Visibility>,
    changes: Vec<(usize, Option<crate::types::Visibility>)>,
}

// gcc's `#pragma pack` state: the alignment in force, and the pushed ones
// with their optional identifiers, each restoring the value in force when
// it was pushed.
#[derive(Default)]
struct PackPragmas {
    current: Option<u64>,
    stack: Vec<(Option<String>, Option<u64>)>,
    changes: Vec<(usize, Option<u64>)>,
}

// One well-formed `#pragma pack`: `pack(n)` and `pack()` (n = 0) set the
// alignment; `pack(push[, id][, n])` saves it first, `pack(pop[, id])`
// restores a saved one.
enum PackAction {
    Set(Option<u64>),
    Push(Option<String>, Option<Option<u64>>),
    Pop(Option<String>, Span),
}

// A header name operand, without its delimiters.
struct HeaderName {
    name: String,
    quoted: bool,
}

impl<'a> Preprocessor<'a> {
    pub fn new(sm: &'a SourceManager, mode: LangMode) -> Self {
        let mut macros = directive::Macros::default();
        let version = mode.stdc_version().map(|v| ("__STDC_VERSION__", v));
        for (name, value) in PREDEFINED_NUMBERS.iter().copied().chain(version) {
            macros.insert(
                name.to_owned(),
                directive::MacroDef::predefined_token(PPKind::PPNumber, value.to_owned()),
            );
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let (date, time) = format_date_time(secs);
        macros.insert(
            "__DATE__".to_owned(),
            directive::MacroDef::predefined_token(PPKind::StrLit, date),
        );
        macros.insert(
            "__TIME__".to_owned(),
            directive::MacroDef::predefined_token(PPKind::StrLit, time),
        );
        macros.insert(
            "__LINE__".to_owned(),
            directive::MacroDef::predefined_line(),
        );
        macros.insert(
            "__FILE__".to_owned(),
            directive::MacroDef::predefined_file(),
        );
        macros.insert(
            "__COUNTER__".to_owned(),
            directive::MacroDef::predefined_counter(),
        );
        Self {
            sm,
            mode,
            optimization: OptimizationLevel::default(),
            pic: None,
            freestanding: false,
            diag: crate::diagnostic::DiagOptions::default(),
            macros,
            macro_stacks: HashMap::new(),
            loaded: HashMap::new(),
            tokenized: HashMap::new(),
            once_files: HashSet::new(),
            include_guards: HashMap::new(),
            events: None,
            pack: None,
            visibility: None,
            fenv_access: Vec::new(),
            location_builtins: Vec::new(),
            // The standard directories for `<...>` names: the built-in
            // freestanding headers, then the cwd, then the system tier.
            // `with_options` splices the user's `-I`/`-isystem` ahead of
            // all of these and `-idirafter` behind them.
            search: std::iter::once(PathBuf::from(BUILTIN_INCLUDE_DIR))
                .chain(std::iter::once(PathBuf::from(".")))
                .chain(system_include_dirs())
                .collect(),
            angle_start: 0,
            found_in: HashMap::new(),
            command_line: Vec::new(),
            forced_includes: Vec::new(),
            root_anchor: None,
        }
    }

    pub fn with_options(mut self, options: &PPOptions) -> Self {
        let standard = std::mem::take(&mut self.search);
        self.search = (options.iquote.iter().cloned())
            .chain(options.include.iter().cloned())
            .chain(options.isystem.iter().cloned())
            .chain(standard)
            .chain(options.idirafter.iter().cloned())
            .collect();
        self.angle_start = options.iquote.len();
        self.command_line = options.macros.clone();
        self.forced_includes = options.forced_includes.clone();
        self.optimization = options.optimization;
        self.pic = options.pic;
        self.freestanding = options.freestanding;
        if self.freestanding {
            self.macros.insert(
                "__STDC_HOSTED__".to_owned(),
                directive::MacroDef::predefined_token(PPKind::PPNumber, "0".to_owned()),
            );
        }
        self.diag = options.diag;
        self
    }

    fn warn(&self, span: &Span, msg: String) -> Result<()> {
        if self.diag.inhibit_warnings {
            return Ok(());
        }
        if self.diag.warnings_as_errors {
            return Err(span.clone().into_error(anyhow!("{msg}")).into());
        }
        self.sm
            .display(span, Some(msg), crate::diagnostic::Level::WARNING);
        Ok(())
    }

    /// Preprocess `path` and everything it includes into one pp-token stream.
    /// The span is the root file's end, for diagnostics at end of input;
    /// the packing changes are each `#pragma pack`'s new maximum member
    /// alignment, from the output index it precedes on.
    pub fn process(mut self, path: impl AsRef<Path>) -> Result<PPOutput> {
        let src = self.load_root(path)?;
        let eof = self.sm.eof_span(src);
        let mut out = Vec::new();
        self.pack = Some(PackPragmas::default());
        self.visibility = Some(VisibilityPragmas::default());
        self.run_forced_includes(&mut out)?;
        self.run_file(src, 0, &mut out)?;
        let pack = self.pack.take().unwrap_or_default().changes;
        let visibility = self.visibility.take().unwrap_or_default().changes;
        Ok(PPOutput {
            tokens: out,
            eof,
            pack,
            visibility,
            fenv_access: self.fenv_access,
            location_builtins: self.location_builtins,
        })
    }

    /// `-E`: preprocess `path` and print the result as C source text, with
    /// gcc-style line markers unless `markers` is off (`-P`).
    pub fn print(mut self, path: impl AsRef<Path>, markers: bool) -> Result<String> {
        let src = self.load_root(path)?;
        self.print_source(src, markers)
    }

    fn print_source(mut self, src: SourceId, markers: bool) -> Result<String> {
        self.events = Some(Vec::new());
        let mut out = Vec::new();
        self.run_forced_includes(&mut out)?;
        self.run_file(src, 0, &mut out)?;
        let events = self.events.take().unwrap_or_default();
        Ok(Printer::new(markers).print(&out, events))
    }

    /// `-dM`: preprocess `path`, then print every macro definition in
    /// gcc's `#define` spelling, sorted by name (`__LINE__` and friends,
    /// whose expansions are not fixed text, are omitted as in gcc).
    pub fn dump_macros(mut self, path: impl AsRef<Path>) -> Result<String> {
        let src = self.load_root(path)?;
        self.run_forced_includes(&mut Vec::new())?;
        self.run_file(src, 0, &mut Vec::new())?;
        let mut names: Vec<&String> = self.macros.keys().collect();
        names.sort();
        let mut out = String::new();
        for name in names {
            // gcc does not dump `__DATE__`/`__TIME__` either
            if matches!(name.as_str(), "__DATE__" | "__TIME__") {
                continue;
            }
            if let Some(line) = self.macros[name].dump_definition(name) {
                out.push_str(&line);
            }
        }
        Ok(out)
    }

    fn load_root(&mut self, path: impl AsRef<Path>) -> Result<SourceId> {
        // gcc's predefined target macros, as ordinary macro definitions
        // from a built-in source (so `-U` and `#undef` apply to them)
        let mut builtin = String::new();
        if !self.freestanding {
            builtin.push_str(HOSTED_PREDEF_MACROS);
        }
        builtin.push_str(TARGET_MACROS);
        if self.mode.gnu {
            builtin.push_str(TARGET_MACROS_GNU);
        }
        if self.mode.std >= Std::C23 {
            builtin.push_str("#define __CHAR8_TYPE__ unsigned char\n");
            builtin.push_str("#define __GCC_ATOMIC_CHAR8_T_LOCK_FREE 2\n");
        }
        builtin.push_str(if self.mode.gnu_inline {
            "#define __GNUC_GNU_INLINE__ 1\n"
        } else {
            "#define __GNUC_STDC_INLINE__ 1\n"
        });
        builtin.push_str(match self.optimization {
            OptimizationLevel::Disabled => "#define __NO_INLINE__ 1\n",
            OptimizationLevel::Enabled | OptimizationLevel::Speed => "#define __OPTIMIZE__ 1\n",
            OptimizationLevel::Size => "#define __OPTIMIZE__ 1\n#define __OPTIMIZE_SIZE__ 1\n",
        });
        if let Some((pie, level)) = self.pic {
            let upper = if pie { "PIE" } else { "PIC" };
            let lower = if pie { "pie" } else { "pic" };
            builtin.push_str(&format!(
                "#define __{upper}__ {level}\n#define __{lower}__ {level}\n"
            ));
        }
        let builtin_src = self.sm.add_source(&builtin, PathBuf::from("<built-in>"));
        self.root_anchor = Some(builtin_src);
        self.run_file(builtin_src, 0, &mut Vec::new())?;
        // gcc's ISO (`c*`) modes define `__STRICT_ANSI__` as an ordinary
        // macro, one a program may `#undef` or redefine
        if !self.mode.gnu {
            let builtin = self
                .sm
                .add_source("#define __STRICT_ANSI__ 1\n", PathBuf::from("<built-in>"));
            self.run_file(builtin, 0, &mut Vec::new())?;
        }
        // then `-D`/`-U`, in order, as the lines of one more source
        if !self.command_line.is_empty() {
            let text: String = self
                .command_line
                .iter()
                .map(MacroOption::directive)
                .collect();
            let options = self.sm.add_source(&text, PathBuf::from("<command-line>"));
            self.run_file(options, 0, &mut Vec::new())?;
        }
        // keep the path as spelled: `__FILE__` and diagnostics name the
        // file as invoked, as gcc's do (identity for `#pragma once`
        // canonicalizes separately in `file_key`)
        self.load_file(path.as_ref())
    }

    // gcc's `-include file`: each file is processed before the main source,
    // searched for as a quoted `#include` name would be.
    fn run_forced_includes(&mut self, out: &mut Vec<PPToken>) -> Result<()> {
        let Some(anchor) = self.root_anchor else {
            return Ok(());
        };
        for file in self.forced_includes.clone() {
            let header = HeaderName { name: file.to_string_lossy().into_owned(), quoted: true };
            let (path, found) = self.find_include(anchor, &header, false);
            let path = if is_builtin_path(&path) {
                path
            } else {
                fs::canonicalize(&path)
                    .map_err(|e| anyhow!("cannot include {}: {e}", path.display()))?
            };
            if self.once_files.contains(&path) {
                continue;
            }
            let src = self.load_file(&path)?;
            if self.is_skipped_by_guard(src) {
                continue;
            }
            match found {
                Some(found) => self.found_in.insert(src, found),
                None => self.found_in.remove(&src),
            };
            self.run_file(src, 1, out)?;
        }
        Ok(())
    }

    fn mark(&mut self, at: usize, loc: &PresumedLocation<'a>, line: u64, flag: &'static str) {
        if let Some(events) = &mut self.events {
            events.push((at, PrintEvent::Mark { loc: loc.clone(), line, flag }));
        }
    }

    // Identity of a file for `#pragma once`: its canonicalised path, so
    // different spellings (`a.h`, `./a.h`, symlinks) count as one file.
    fn file_key(&self, src: SourceId) -> PathBuf {
        let path = self.sm.path(src);
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    fn load_file(&mut self, path: &Path) -> Result<SourceId> {
        if let Some(&id) = self.loaded.get(path) {
            return Ok(id);
        }
        if is_builtin_path(path) {
            let name = path.file_name().unwrap().to_string_lossy();
            let text = builtin_header(&name).expect("is_builtin_path checked the name");
            let id = self.sm.add_source(text, path.to_path_buf());
            self.loaded.insert(path.to_path_buf(), id);
            return Ok(id);
        }
        let buf = fs::read(path)?;
        let id = self.sm.add_source_bytes(&buf, path.to_path_buf());
        self.loaded.insert(path.to_path_buf(), id);
        Ok(id)
    }

    fn is_skipped_by_guard(&self, src: SourceId) -> bool {
        self.include_guards
            .get(&src)
            .is_some_and(|guard| directive::is_defined(&self.macros, guard))
    }

    fn tokenize_source(&mut self, src: SourceId) -> Result<Rc<TokenizedSource>> {
        if let Some(cached) = self.tokenized.get(&src) {
            return Ok(Rc::clone(cached));
        }
        let tokenized = Rc::new(
            LogicalSource::from_physical(src, self.sm.chars(src), self.mode.trigraphs())
                .tokenize(self.mode)?,
        );
        self.tokenized.insert(src, Rc::clone(&tokenized));
        Ok(tokenized)
    }

    /// Translation phase 4: walk a file's logical lines, executing directives
    /// under per-file conditional state and expanding live text lines into
    /// `out`.
    fn run_file(&mut self, src: SourceId, depth: usize, out: &mut Vec<PPToken>) -> Result<()> {
        let tokenized = self.tokenize_source(src)?;
        let mut presumed = PresumedLocation::for_source(self.sm, src, self.mode);
        let mut conds = CondStack::new();
        let mut guard_state = GuardState::Start;
        let mut lines = LineCursor::new(&tokenized);
        self.mark(out.len(), &presumed, 1, if depth == 0 { "" } else { " 1" });

        while let Some(line) = lines.next() {
            match line {
                Line::Directive { tokens, eol_phys } => {
                    self.run_directive(
                        src,
                        depth,
                        tokens,
                        eol_phys,
                        &mut conds,
                        &mut guard_state,
                        &mut presumed,
                        out,
                    )?;
                }
                Line::Text(tokens) => {
                    guard_state.on_text(conds.depth());
                    if conds.is_active() {
                        let mut text = directive::TextExpansion::new(tokens, &mut lines, &presumed);
                        loop {
                            let from = out.len();
                            let step = text.run(&self.macros, out)?;
                            if self.pack.is_some() {
                                for (i, token) in out.iter().enumerate().skip(from) {
                                    if token.kind != PPKind::Ident {
                                        continue;
                                    }
                                    let builtin = match token.text.as_str() {
                                        "__builtin_LINE" => {
                                            LocationBuiltin::Line(presumed.line(&token.span))
                                        }
                                        "__builtin_FILE" => {
                                            let mut literal = token.clone();
                                            literal.text = presumed.file.clone();
                                            literal.kind = PPKind::StrLit;
                                            let TokenKind::StrLit { value, .. } =
                                                literal.promote(self.mode)?.kind
                                            else {
                                                unreachable!("promoted string literal");
                                            };
                                            LocationBuiltin::File(value)
                                        }
                                        _ => continue,
                                    };
                                    self.location_builtins.push((i, builtin));
                                }
                            }
                            match step {
                                directive::TextStep::Done => break,
                                directive::TextStep::Pragma(op) => {
                                    self.pragma_operator(src, op, &presumed, out.len())?;
                                }
                                directive::TextStep::Directive { tokens, eol_phys, resume } => {
                                    // Execute the directive met inside the
                                    // `_Pragma` operand, then resume it.
                                    drop(text);
                                    self.run_directive(
                                        src,
                                        depth,
                                        &tokens,
                                        eol_phys,
                                        &mut conds,
                                        &mut guard_state,
                                        &mut presumed,
                                        out,
                                    )?;
                                    text = directive::TextExpansion::new(
                                        &resume, &mut lines, &presumed,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        conds.finish()?;
        if let Some(guard) = guard_state.finish() {
            self.include_guards.entry(src).or_insert(guard);
        }
        Ok(())
    }

    // Execute one directive line (the tokens after its `#`): a line of
    // the file, or one met inside a `_Pragma` operand (gcc executes the
    // latter and continues the operand).
    #[allow(clippy::too_many_arguments)]
    fn run_directive(
        &mut self,
        src: SourceId,
        depth: usize,
        tokens: &[PPToken],
        eol_phys: usize,
        conds: &mut CondStack,
        guard_state: &mut GuardState,
        presumed: &mut PresumedLocation<'a>,
        out: &mut Vec<PPToken>,
    ) -> Result<()> {
        let dir = Directive::parse(tokens, eol_phys, self.mode);
        guard_state.on_directive(conds.depth(), &dir);
        // gcc honours `#pragma once` even in a skipped group, and
        // consumes it rather than printing it under `-E`.
        let once = matches!(&dir, Directive::Pragma { rest: [t, ..], .. }
            if t.kind == PPKind::Ident && t.text == "once");
        if once {
            self.once_files.insert(self.file_key(src));
        }
        if !conds.is_active() && !matches!(dir, Directive::Conditional { .. }) {
            return Ok(());
        }
        match dir {
            Directive::Null => {}
            Directive::Unknown(name) => {
                let msg = if matches!(name.text.as_str(), "elifdef" | "elifndef") {
                    format!("`#{}` is a C23 directive (or GNU extension)", name.text)
                } else {
                    "unknown or malformed preprocessing directive".to_owned()
                };
                return Err(name.err(msg).into());
            }
            Directive::Conditional { kind, name, rest } => {
                conds.step(kind, name, rest, |c| {
                    self.branch_value(src, c, name, rest, presumed)
                })?;
            }
            Directive::Define { name, rest } => {
                if directive::define(&mut self.macros, name, rest)?
                    && let Some(macro_name) = rest.first()
                {
                    let msg = format!("\"{}\" redefined", macro_name.text);
                    if self.diag.pedantic_errors && !self.diag.inhibit_warnings {
                        return Err(macro_name.span.clone().into_error(anyhow!("{msg}")).into());
                    }
                    self.warn(&macro_name.span, msg)?;
                }
            }
            Directive::Undef { name, rest } => {
                directive::undef(&mut self.macros, name, rest)?;
            }
            Directive::Pragma { name, rest } => {
                let consumed = self.pragma(src, rest, out.len())?;
                if !consumed && let Some(events) = &mut self.events {
                    let line = presumed.line(&name.span);
                    let tokens = rest.to_vec();
                    let pragma = PrintEvent::Pragma { line, tokens, operator: false };
                    events.push((out.len(), pragma));
                }
            }
            Directive::Line { name, rest, eol_phys } => {
                self.line_directive(presumed, name, rest, eol_phys)?;
                self.mark(out.len(), presumed, presumed.next_line(eol_phys), "");
            }
            Directive::Error { name, rest } => {
                return Err(name.err(format_diagnostic(name, rest)).into());
            }
            Directive::Warning { name, rest } => {
                self.warn(&name.span, format_diagnostic(name, rest))?;
            }
            Directive::Embed { name, rest } => {
                out.extend(self.embed(src, name, rest, presumed)?);
            }
            Directive::Include { name, rest, eol_phys } => {
                if self.include(src, depth, name, rest, presumed, out)? {
                    let back = presumed.next_line(eol_phys);
                    self.mark(out.len(), presumed, back, " 2");
                }
            }
        }
        Ok(())
    }

    fn branch_value(
        &self,
        current_src: SourceId,
        condition: Condition,
        name: &PPToken,
        rest: &[PPToken],
        presumed: &PresumedLocation<'_>,
    ) -> Result<bool> {
        match condition {
            Condition::Expression => self.eval_condition(current_src, name, rest, presumed),
            Condition::Defined | Condition::NotDefined => {
                let [PPToken { text, kind: PPKind::Ident, .. }] = rest else {
                    return Err(name
                        .err(format!(
                            "expected exactly one identifier after `#{}`",
                            name.text
                        ))
                        .into());
                };
                Ok(directive::is_defined(&self.macros, text)
                    != matches!(condition, Condition::NotDefined))
            }
        }
    }

    // Execute a `#pragma` (or `_Pragma` payload) met before output index
    // `at`. Returns `true` if the pragma was consumed by the preprocessor
    // (and must not be emitted in `-E`).
    fn pragma(&mut self, current_src: SourceId, rest: &[PPToken], at: usize) -> Result<bool> {
        let Some(first) = rest.first().filter(|t| t.kind == PPKind::Ident) else {
            return Ok(false);
        };
        match first.text.as_str() {
            "once" => {
                self.once_files.insert(self.file_key(current_src));
                return Ok(true);
            }
            "push_macro" | "pop_macro" => {
                self.pragma_macro_stack(first, &rest[1..])?;
                return Ok(true);
            }
            "pack" => {
                if let Some(mut pack) = self.pack.take() {
                    let result = self.pragma_pack(&mut pack, first, &rest[1..], at);
                    self.pack = Some(pack);
                    result?;
                }
                return Ok(false);
            }
            "GCC" => {
                if let Some(mut vis) = self.visibility.take() {
                    let result = self.pragma_gcc_visibility(&mut vis, first, &rest[1..], at);
                    self.visibility = Some(vis);
                    result?;
                }
                return Ok(false);
            }
            "STDC" => {
                if let [_, name, setting] = rest
                    && name.text == "FENV_ACCESS"
                    && let Some(enabled) = match setting.text.as_str() {
                        "ON" => Some(true),
                        "OFF" | "DEFAULT" => Some(false),
                        _ => None,
                    }
                {
                    self.fenv_access.push((at, enabled, first.span.clone()));
                }
            }
            _ => {}
        }
        Ok(false)
    }

    // gcc's `#pragma GCC visibility push(default|hidden|protected|internal)`
    // and `#pragma GCC visibility pop`. Malformed forms and unmatched pops
    // warn and are ignored, as in gcc.
    fn pragma_gcc_visibility(
        &self,
        vis: &mut VisibilityPragmas,
        first: &PPToken,
        args: &[PPToken],
        at: usize,
    ) -> Result<()> {
        let Some(sub) = args
            .first()
            .filter(|t| t.kind == PPKind::Ident && t.text == "visibility")
        else {
            return Ok(());
        };
        let rest = &args[1..];
        match rest {
            [action] if action.kind == PPKind::Ident && action.text == "pop" => {
                if vis.stack.pop().is_none() {
                    self.warn(
                        &first.span,
                        "no matching push for `#pragma GCC visibility pop`".into(),
                    )?;
                } else {
                    vis.changes.push((at, vis.stack.last().copied()));
                }
            }
            [action, lparen, arg, rparen]
                if action.kind == PPKind::Ident
                    && action.text == "push"
                    && lparen.is_punct(Punct::LParen)
                    && arg.kind == PPKind::Ident
                    && rparen.is_punct(Punct::RParen) =>
            {
                if let Some(v) = crate::types::Visibility::parse(&arg.text) {
                    vis.stack.push(v);
                    vis.changes.push((at, Some(v)));
                } else {
                    self.warn(
                        &first.span,
                        "`#pragma GCC visibility push()` must specify `default`, `internal`, \
                         `hidden` or `protected`"
                            .into(),
                    )?;
                }
            }
            [action, ..] if action.kind == PPKind::Ident && action.text == "push" => {
                self.warn(
                    &first.span,
                    "`#pragma GCC visibility push()` must specify `default`, `internal`, \
                     `hidden` or `protected`"
                        .into(),
                )?;
            }
            [action, ..] if action.kind == PPKind::Ident && action.text == "pop" => {
                self.warn(
                    &action.span,
                    "extra tokens at end of `#pragma GCC visibility pop`".into(),
                )?;
            }
            _ => {
                self.warn(&sub.span, "malformed `#pragma GCC visibility`".into())?;
            }
        }
        Ok(())
    }

    // gcc's `#pragma push_macro("NAME")` saves the definition of NAME (or
    // that it is undefined); `#pragma pop_macro("NAME")` restores the most
    // recently saved one, and is a no-op with none saved.
    fn pragma_macro_stack(&mut self, kind_tok: &PPToken, args: &[PPToken]) -> Result<()> {
        let [lparen, string, rparen, extra @ ..] = args else {
            let at = args.first().unwrap_or(kind_tok);
            return Err(at
                .err(format!("invalid `#pragma {}` directive", kind_tok.text))
                .into());
        };
        if !lparen.is_punct(Punct::LParen)
            || string.kind != PPKind::StrLit
            || !rparen.is_punct(Punct::RParen)
        {
            return Err(lparen
                .err(format!("invalid `#pragma {}` directive", kind_tok.text))
                .into());
        }
        if let Some(extra) = extra.first() {
            self.warn(
                &extra.span,
                "extra tokens at end of `#pragma` directive".into(),
            )?;
        }
        let name = destringize(&string.text);
        // Predefined macros can be neither redefined nor undefined, so
        // saving and restoring them is moot.
        if self
            .macros
            .get(&name)
            .is_some_and(directive::MacroDef::is_predefined)
        {
            return Ok(());
        }
        if kind_tok.text == "push_macro" {
            let saved = self.macros.get(&name).cloned();
            self.macro_stacks.entry(name).or_default().push(saved);
        } else if let Some(saved) = self.macro_stacks.get_mut(&name).and_then(Vec::pop) {
            match saved {
                Some(def) => self.macros.insert(name, def),
                None => self.macros.remove(&name),
            };
        }
        Ok(())
    }

    // gcc's `#pragma pack`, whose operands (on x86-64 Linux) are not
    // macro-expanded. As in gcc, a malformed or invalid one is a warning
    // and otherwise ignored, and so is a `pop` with nothing pushed. The
    // state in force where a record's definition ends caps its members'
    // alignment: the parser reads it off the changes recorded here.
    fn pragma_pack(
        &self,
        pack: &mut PackPragmas,
        name: &PPToken,
        args: &[PPToken],
        at: usize,
    ) -> Result<()> {
        let Some(action) = self.parse_pragma_pack(name, args)? else {
            return Ok(());
        };
        match action {
            PackAction::Set(align) => pack.current = align,
            PackAction::Push(id, align) => {
                pack.stack.push((id, pack.current));
                if let Some(align) = align {
                    pack.current = align;
                }
            }
            PackAction::Pop(id, span) => {
                if pack.stack.is_empty() {
                    let msg =
                        "`#pragma pack (pop)` encountered without matching `#pragma pack (push)`";
                    return self.warn(&span, msg.into());
                }
                // popping to an identifier drops everything pushed after it;
                // an unknown one pops just the last push
                if let Some(id) = id {
                    let found = pack
                        .stack
                        .iter()
                        .rposition(|(i, _)| i.as_ref() == Some(&id));
                    match found {
                        Some(pos) => pack.stack.truncate(pos + 1),
                        None => self.warn(
                            &span,
                            format!(
                                "`#pragma pack(pop, {id})` encountered without matching \
                                 `#pragma pack(push, {id})`"
                            ),
                        )?,
                    }
                }
                pack.current = pack.stack.pop().expect("a push to pop").1;
            }
        }
        pack.changes.push((at, pack.current));
        Ok(())
    }

    fn parse_pragma_pack(&self, name: &PPToken, args: &[PPToken]) -> Result<Option<PackAction>> {
        let ignored = |at: &PPToken, msg: &str| {
            self.warn(&at.span, format!("{msg} - ignored"))
                .map(|()| None)
        };
        if !args.first().is_some_and(|t| t.is_punct(Punct::LParen)) {
            return ignored(name, "missing `(` after `#pragma pack`");
        }
        let mut i = 2;
        let (action, malformed) = match args.get(1) {
            Some(t) if t.is_punct(Punct::RParen) => {
                i = 1;
                (PackAction::Set(None), "malformed `#pragma pack`")
            }
            Some(t) if t.kind == PPKind::PPNumber => match self.pack_alignment(t)? {
                Some(align) => (PackAction::Set(align), "malformed `#pragma pack`"),
                None => return Ok(None),
            },
            Some(t) if t.kind == PPKind::Ident && matches!(t.text.as_str(), "push" | "pop") => {
                let push = t.text == "push";
                let malformed = if push {
                    "malformed `#pragma pack(push[, id][, <n>])`"
                } else {
                    "malformed `#pragma pack(pop[, id])`"
                };
                // `, id` and (pushing) `, n`, each at most once, in any order
                let (mut id, mut align) = (None, None);
                while args.get(i).is_some_and(|t| t.is_punct(Punct::Comma)) {
                    match args.get(i + 1) {
                        Some(t) if t.kind == PPKind::Ident && id.is_none() => {
                            id = Some(t.text.clone());
                        }
                        Some(t) if t.kind == PPKind::PPNumber && push && align.is_none() => {
                            match self.pack_alignment(t)? {
                                Some(a) => align = Some(a),
                                None => return Ok(None),
                            }
                        }
                        _ => return ignored(name, malformed),
                    }
                    i += 2;
                }
                let action = if push {
                    PackAction::Push(id, align)
                } else {
                    PackAction::Pop(id, name.span.clone())
                };
                (action, malformed)
            }
            Some(t) if t.kind == PPKind::Ident => {
                return ignored(
                    t,
                    &format!("unknown action `{}` for `#pragma pack`", t.text),
                );
            }
            _ => return ignored(name, "malformed `#pragma pack`"),
        };
        if !args.get(i).is_some_and(|t| t.is_punct(Punct::RParen)) {
            return ignored(name, malformed);
        }
        if let Some(junk) = args.get(i + 1) {
            self.warn(&junk.span, "junk at end of `#pragma pack`".into())?;
        }
        Ok(Some(action))
    }

    // A `#pragma pack` alignment: `Some(None)` for 0 (natural alignment),
    // `None` once warned about an invalid one. gcc reads the constant as
    // an `int`, keeping its low 32 bits.
    fn pack_alignment(&self, tok: &PPToken) -> Result<Option<Option<u64>>> {
        let Ok(Token { kind: TokenKind::IntConst { value, .. }, .. }) = tok.promote(self.mode)
        else {
            self.warn(
                &tok.span,
                "invalid constant in `#pragma pack` - ignored".into(),
            )?;
            return Ok(None);
        };
        let value = value as u32;
        if !matches!(value, 0 | 1 | 2 | 4 | 8 | 16) {
            let msg = format!("alignment must be a small power of two, not {value}");
            self.warn(&tok.span, msg)?;
            return Ok(None);
        }
        Ok(Some((value != 0).then_some(u64::from(value))))
    }

    // N3220 6.10.9: execute a `_Pragma` operator met in text: destringize its
    // operand and process the result as the tokens of a `#pragma` line. Under
    // `-E`, a pragma the preprocessor does not consume prints on its own line.
    fn pragma_operator(
        &mut self,
        current_src: SourceId,
        op: directive::PragmaOp,
        presumed: &PresumedLocation<'_>,
        at: usize,
    ) -> Result<()> {
        let id = self
            .sm
            .add_source(&destringize(&op.string.text), PathBuf::from("<_Pragma>"));
        // A string literal holds no new-line, so this is one logical line.
        let tokenized = LogicalSource::from_physical(id, self.sm.chars(id), self.mode.trigraphs())
            .tokenize(self.mode)?;
        let mut rest = tokenized
            .line(0)
            .map(|l| l.tokens.to_vec())
            .unwrap_or_default();
        // Diagnostics point at the operand, as the pragma's source text.
        for tok in &mut rest {
            tok.span = op.string.span.clone();
        }
        let consumed = self.pragma(current_src, &rest, at)?;
        if !consumed && let Some(events) = &mut self.events {
            let line = presumed.line(&op.op.span);
            events.push((
                at,
                PrintEvent::Pragma { line, tokens: rest, operator: true },
            ));
        }
        Ok(())
    }

    // N3220 6.10.6: update the current file's presumed line and optional file name.
    fn line_directive(
        &self,
        presumed: &mut PresumedLocation<'_>,
        name: &PPToken,
        rest: &[PPToken],
        eol_phys: usize,
    ) -> Result<()> {
        let line = directive::expand(rest, &self.macros, presumed)?;
        let Some(number) = line.first() else {
            return Err(name.err("expected line number in `#line` directive").into());
        };
        let digits = number.text.replace('\'', "");
        let new_line =
            if number.kind == PPKind::PPNumber && digits.bytes().all(|b| b.is_ascii_digit()) {
                digits
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=2147483647).contains(n))
            } else {
                None
            };
        let Some(new_line) = new_line else {
            return Err(number
                .err("invalid line number in `#line` directive")
                .into());
        };
        let new_file = if let Some(file) = line.get(1) {
            if file.kind != PPKind::StrLit || !file.text.starts_with('"') {
                return Err(file.err("expected file string in `#line` directive").into());
            }
            Some(file.text.clone())
        } else {
            None
        };
        if let Some(extra) = line.get(2) {
            return Err(extra.err("extra tokens in `#line` directive").into());
        }
        presumed.apply_line(eol_phys, new_line, new_file);
        Ok(())
    }

    // `#embed` and `__has_embed` resources: N3220 6.10.4.1 quoted names are
    // first sought in the includer's directory; the implementation's search
    // directory (for `<...>` too) is the cwd.
    fn resolve_header_operand<'t>(
        &self,
        current_src: SourceId,
        fallback_anchor: &PPToken,
        operand: &'t [PPToken],
    ) -> Result<(PathBuf, &'t [PPToken])> {
        let (header, rest) = Self::header_operand(fallback_anchor, operand)?;
        let local = self.local_path(current_src, &header.name);
        let path = if header.quoted && open_readable_file(&local).is_ok() {
            local
        } else {
            PathBuf::from(header.name)
        };
        Ok((path, rest))
    }

    fn local_path(&self, current_src: SourceId, name: &str) -> PathBuf {
        let path = self.sm.path(current_src);
        path.parent().unwrap_or(Path::new(".")).join(name)
    }

    // N3220 6.10.3 with gcc's search order: a quoted name tries the
    // includer's directory, then the `-iquote` directories; both forms then
    // try `-I`, `-isystem`, the standard directory and `-idirafter`.
    // `#include_next` resumes after the directory the current file was found
    // in, acting as `#include` in a file no search found. Returns the path
    // (the bare name if not found) and the chain index it was found at.
    fn find_include(
        &self,
        current_src: SourceId,
        header: &HeaderName,
        next: bool,
    ) -> (PathBuf, Option<usize>) {
        let resume = next.then(|| self.found_in.get(&current_src)).flatten();
        let start = match resume {
            Some(&found) => found + 1,
            None if header.quoted => {
                let local = self.local_path(current_src, &header.name);
                if open_readable_file(&local).is_ok() {
                    return (local, None);
                }
                0
            }
            None => self.angle_start,
        };
        for (i, dir) in self.search.iter().enumerate().skip(start) {
            let path = dir.join(&header.name);
            if dir == Path::new(BUILTIN_INCLUDE_DIR) {
                if builtin_header(&header.name).is_some() {
                    return (path, Some(i));
                }
            } else if open_readable_file(&path).is_ok() {
                return (path, Some(i));
            }
        }
        (PathBuf::from(&header.name), None)
    }

    // N3220 6.10.3, 6.10.4.1, 6.10.2: parse a leading header name (`"..."`,
    // `<...>`, or expanded `< ... >`) from an already macro-expanded slice.
    // Shared by `#include`, `#embed`, `__has_include`, and `__has_embed`.
    fn header_operand<'t>(
        fallback_anchor: &PPToken,
        operand: &'t [PPToken],
    ) -> Result<(HeaderName, &'t [PPToken])> {
        let anchor = operand.first().unwrap_or(fallback_anchor);
        let (spelling, used) = match operand.first() {
            Some(t) if matches!(t.kind, PPKind::Header | PPKind::StrLit) => (t.text.clone(), 1),
            Some(t) if t.is_punct(Punct::Lt) => {
                let Some(end) = operand.iter().position(|t| t.is_punct(Punct::Gt)) else {
                    return Err(anchor
                        .err("expected header name in preprocessing directive")
                        .into());
                };
                (
                    operand[..=end]
                        .iter()
                        .map(|t| t.text.as_str())
                        .collect::<String>(),
                    end + 1,
                )
            }
            _ => {
                return Err(anchor
                    .err("expected header name in preprocessing directive")
                    .into());
            }
        };
        let quoted = spelling.starts_with('"') && spelling.ends_with('"');
        if !(quoted || spelling.starts_with('<') && spelling.ends_with('>')) || spelling.len() <= 2
        {
            return Err(anchor
                .err("invalid header name in preprocessing directive")
                .into());
        }
        let name = spelling[1..spelling.len() - 1].to_owned();
        Ok((HeaderName { name, quoted }, &operand[used..]))
    }

    // N3220 6.10.3, 6.10.4.1: expand the directive line exactly once (a literal
    // `PPKind::Header` token is unaffected by expansion, while macro-given
    // resource names and parameter clauses are each expanded once).
    fn resource_operand(
        &self,
        current_src: SourceId,
        name: &PPToken,
        rest: &[PPToken],
        presumed: &PresumedLocation<'_>,
    ) -> Result<(PathBuf, Vec<PPToken>)> {
        let operand = directive::expand(rest, &self.macros, presumed)?;
        let (path, trailing) = self.resolve_header_operand(current_src, name, &operand)?;
        Ok((path, trailing.to_vec()))
    }

    fn embed(
        &self,
        current_src: SourceId,
        name: &PPToken,
        rest: &[PPToken],
        presumed: &PresumedLocation<'_>,
    ) -> Result<Vec<PPToken>> {
        let (path, param_tokens) = self.resource_operand(current_src, name, rest, presumed)?;
        let params = EmbedParams::parse_directive(&param_tokens, name, self, current_src)?;
        let bytes = read_embed_resource(&path, &params, name)?;
        Ok(emit_embed_tokens(&bytes, params, name))
    }

    // Whether the file was entered: `#pragma once` may skip it.
    fn include(
        &mut self,
        current_src: SourceId,
        depth: usize,
        name: &PPToken,
        rest: &[PPToken],
        presumed: &PresumedLocation<'_>,
        out: &mut Vec<PPToken>,
    ) -> Result<bool> {
        if depth >= MAX_INCLUDE_DEPTH {
            return Err(name.err("include nesting exceeds 200").into());
        }
        let operand = directive::expand(rest, &self.macros, presumed)?;
        let (header, trailing) = Self::header_operand(name, &operand)?;
        if let Some(extra) = trailing.first() {
            return Err(extra
                .err(format!("extra tokens in `#{}` directive", name.text))
                .into());
        }
        let (path, found) = self.find_include(current_src, &header, name.text == "include_next");
        let anchor = rest.first().unwrap_or(name);
        let path = if is_builtin_path(&path) {
            path
        } else {
            fs::canonicalize(&path)
                .map_err(|e| anchor.err(format!("cannot include {}: {e}", path.display())))?
        };
        if self.once_files.contains(&path) {
            return Ok(false);
        }
        let header = path.display();
        let src = self
            .load_file(&path)
            .map_err(|e| anchor.err(format!("cannot include {header}: {e}")))?;
        if self.is_skipped_by_guard(src) {
            return Ok(false);
        }
        match found {
            Some(found) => self.found_in.insert(src, found),
            None => self.found_in.remove(&src),
        };
        self.run_file(src, depth + 1, out)?;
        Ok(true)
    }

    // N3220 6.10.2p13 protects defined operands before ordinary replacement.
    fn eval_condition(
        &self,
        current_src: SourceId,
        name: &PPToken,
        rest: &[PPToken],
        presumed: &PresumedLocation<'_>,
    ) -> Result<bool> {
        if rest.is_empty() {
            return Err(name
                .err(format!("`#{}` with no expression", name.text))
                .into());
        }
        let resolved = self.resolve_defined(rest);
        let line = directive::expand(&resolved, &self.macros, presumed)?;
        let value = Eval::new(self, current_src, &line, name, 0).parse(true)?;
        Ok(value.truthy())
    }

    // N3220 6.10.2p13: valid defined operands are protected from replacement.
    // A bare defined in an unused argument can disappear during replacement;
    // malformed surviving uses are diagnosed by Eval. Tokens inside balanced
    // `__has_include(...)`, `__has_embed(...)`, and `__has_c_attribute(...)`
    // clauses are copied verbatim so `defined` inside embed `limit(...)` is
    // diagnosed per 6.10.4.2p2 rather than prematurely rewritten.
    fn resolve_defined(&self, tokens: &[PPToken]) -> Vec<PPToken> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut i = 0;
        while i < tokens.len() {
            if tokens[i].kind == PPKind::Ident
                && directive::is_cond_op(&tokens[i].text)
                && tokens.get(i + 1).is_some_and(|t| t.is_punct(Punct::LParen))
            {
                out.push(tokens[i].clone());
                out.push(tokens[i + 1].clone());
                i += 2;
                let mut depth: usize = 1;
                while i < tokens.len() && depth > 0 {
                    if tokens[i].is_punct(Punct::LParen) {
                        depth += 1;
                    } else if tokens[i].is_punct(Punct::RParen) {
                        depth -= 1;
                    }
                    out.push(tokens[i].clone());
                    i += 1;
                }
                continue;
            }
            if tokens[i].kind == PPKind::Ident && tokens[i].text == "defined" {
                let matched = match &tokens[i + 1..] {
                    [PPToken { text, kind: PPKind::Ident, .. }, ..] => Some((text, 2)),
                    [l, PPToken { text, kind: PPKind::Ident, .. }, r, ..]
                        if l.is_punct(Punct::LParen) && r.is_punct(Punct::RParen) =>
                    {
                        Some((text, 4))
                    }
                    _ => None,
                };
                if let Some((name, used)) = matched {
                    out.push(PPToken {
                        spelling: None,
                        text: if directive::is_defined(&self.macros, name) {
                            "1"
                        } else {
                            "0"
                        }
                        .to_owned(),
                        kind: PPKind::PPNumber,
                        nl: false,
                        ws: tokens[i].ws,
                        span: tokens[i].span.clone(),
                        hs: HideSet::default(),
                    });
                    i += used;
                    continue;
                }
            }
            out.push(tokens[i].clone());
            i += 1;
        }
        out
    }
}

// What `-E` prints besides the tokens: a gcc line marker (`# line "file"
// flag`, after which `loc` places the tokens) or a `#pragma` line (from a
// directive, or from a `_Pragma` operator within line `line`).
enum PrintEvent<'a> {
    Mark { loc: PresumedLocation<'a>, line: u64, flag: &'static str },
    Pragma { line: u64, tokens: Vec<PPToken>, operator: bool },
}

// `-E` output: each token in its source spelling, the tokens of one source
// line on one output line. A token with leading white space gets one space
// before it, and so does one that would otherwise re-lex differently glued
// to what precedes it (gcc's "avoid paste"). With markers, a gap of 8 or
// more lines becomes a marker, as in gcc; without (`-P`), gaps vanish.
struct Printer<'a> {
    markers: bool,
    text: String,
    loc: Option<PresumedLocation<'a>>,
    line: u64,
    // The last token on the output line ("" at its start), and the one
    // glued directly before it, if any.
    prev: String,
    before: String,
}

impl<'a> Printer<'a> {
    fn new(markers: bool) -> Self {
        Self {
            markers,
            text: String::new(),
            loc: None,
            line: 1,
            prev: String::new(),
            before: String::new(),
        }
    }

    fn print(mut self, tokens: &[PPToken], events: Vec<(usize, PrintEvent<'a>)>) -> String {
        let mut events = events.into_iter().peekable();
        for (i, token) in tokens.iter().enumerate() {
            while let Some((_, event)) = events.next_if(|(at, _)| *at == i) {
                self.event(event);
            }
            // Every token is spanned in the file read when it was produced
            // (macro output takes its invocation's span), the one `loc` places.
            if let Some(loc) = &self.loc {
                let line = loc.line(&token.span);
                self.advance(line);
            }
            self.word(token.spelling_text(), token.ws);
        }
        for (_, event) in events {
            self.event(event);
        }
        self.end_line();
        self.text
    }

    fn event(&mut self, event: PrintEvent<'a>) {
        match event {
            PrintEvent::Mark { loc, line, flag } => {
                self.end_line();
                if self.markers {
                    self.text += &format!("# {line} {}{flag}\n", loc.file);
                }
                self.loc = Some(loc);
                self.line = line;
            }
            PrintEvent::Pragma { line, tokens, operator } => {
                self.advance(line);
                self.end_line();
                self.word("#pragma", false);
                for (i, token) in tokens.iter().enumerate() {
                    self.word(token.spelling_text(), i == 0 || token.ws);
                }
                self.end_line();
                // The rest of a `_Pragma`'s line follows on a new output
                // line, which a marker places back on its source line.
                if operator {
                    if self.markers
                        && let Some(loc) = &self.loc
                    {
                        self.text += &format!("# {line} {}\n", loc.file);
                    }
                    self.line = line;
                }
            }
        }
    }

    // Move the output to presumed line `line`, if it lies ahead.
    fn advance(&mut self, line: u64) {
        if line <= self.line {
            return;
        }
        if !self.markers {
            self.end_line();
        } else if line - self.line < 8 {
            for _ in self.line..line {
                self.text.push('\n');
            }
            self.prev.clear();
        } else if let Some(loc) = &self.loc {
            let file = loc.file.clone();
            self.end_line();
            self.text += &format!("# {line} {file}\n");
        }
        self.line = line;
    }

    fn end_line(&mut self) {
        if !self.prev.is_empty() {
            self.text.push('\n');
            self.line += 1;
            self.prev.clear();
        }
    }

    fn word(&mut self, spelling: &str, ws: bool) {
        if self.prev.is_empty() {
            self.before.clear();
        } else if ws || pastes(&self.before, &self.prev, spelling) {
            self.text.push(' ');
            self.before.clear();
        } else {
            self.before = std::mem::take(&mut self.prev);
        }
        self.text.push_str(spelling);
        self.prev = spelling.to_owned();
    }
}

// Whether printing `next` straight after `prev` (itself glued after
// `before`, or "") would re-lex differently: `prev` must remain one whole
// token, `before` too (`.` `.` `.`), and no comment may open.
fn pastes(before: &str, prev: &str, next: &str) -> bool {
    // whether maximal munch over `head` `tail` `next` glued reads past `head`
    let overruns = |head: &str, tail: &str| {
        let chars: Vec<char> = [head, tail, next].concat().chars().collect();
        lex_pp_token(&chars, LexMode::Normal).map(|(len, _)| len) != Some(head.chars().count())
    };
    prev.ends_with('/') && next.starts_with(['/', '*'])
        || overruns(prev, "")
        || !before.is_empty() && overruns(before, prev)
}

fn open_readable_file(path: &Path) -> std::io::Result<fs::File> {
    let file = fs::File::open(path)?;
    if file.metadata()?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::IsADirectory,
            "is a directory",
        ));
    }
    Ok(file)
}

/// Validated `#embed` parameters (N3220 6.10.4.2–6.10.4.5): each standard
/// parameter appears at most once with balanced delimiters; `limit` and
/// `gnu::offset` are evaluated as non-negative integer constant expressions.
struct EmbedParams {
    limit: Option<usize>,
    offset: u64,
    prefix: Option<Vec<PPToken>>,
    suffix: Option<Vec<PPToken>>,
    if_empty: Option<Vec<PPToken>>,
}

enum EmbedQueryParams {
    Supported(EmbedParams),
    Unsupported,
}

impl EmbedParams {
    fn parse_directive(
        parameters: &[PPToken],
        anchor: &PPToken,
        pp: &Preprocessor<'_>,
        current_src: SourceId,
    ) -> Result<Self> {
        let (params, _) = Self::parse_inner(parameters, anchor, pp, current_src, 0, true, false)?;
        Ok(params)
    }

    fn parse_query(
        parameters: &[PPToken],
        anchor: &PPToken,
        pp: &Preprocessor<'_>,
        current_src: SourceId,
        depth: usize,
        live: bool,
    ) -> Result<EmbedQueryParams> {
        let (params, unsupported) =
            Self::parse_inner(parameters, anchor, pp, current_src, depth, live, true)?;
        if unsupported {
            Ok(EmbedQueryParams::Unsupported)
        } else {
            Ok(EmbedQueryParams::Supported(params))
        }
    }

    fn parse_inner(
        parameters: &[PPToken],
        anchor: &PPToken,
        pp: &Preprocessor<'_>,
        current_src: SourceId,
        depth: usize,
        live: bool,
        allow_unsupported: bool,
    ) -> Result<(Self, bool)> {
        let mut limit_tokens = None;
        let mut offset_tokens = None;
        let mut prefix = None;
        let mut suffix = None;
        let mut if_empty = None;
        let mut unsupported = false;
        let mut at = 0;

        while let Some(parameter) = parameters.get(at) {
            if parameter.kind != PPKind::Ident {
                return Err(parameter.err("unsupported embed parameter").into());
            }
            // N3220 6.10.4.1p1: embed-prefixed-parameter (`ident :: ident`).
            let (namespace, parameter_name, name_len) = if parameters
                .get(at + 1)
                .is_some_and(|t| t.is_punct(Punct::ColonColon))
            {
                let Some(second) = parameters.get(at + 2) else {
                    return Err(parameter
                        .err("expected embed parameter name after `::`")
                        .into());
                };
                if second.kind != PPKind::Ident {
                    return Err(second
                        .err("expected embed parameter name after `::`")
                        .into());
                }
                (parameter.text.as_str(), second.text.as_str(), 3)
            } else {
                ("", parameter.text.as_str(), 1)
            };
            let slot = match (namespace, parameter_name) {
                ("", "limit" | "__limit__") => &mut limit_tokens,
                ("", "prefix" | "__prefix__") => &mut prefix,
                ("", "suffix" | "__suffix__") => &mut suffix,
                ("", "if_empty" | "__if_empty__") => &mut if_empty,
                ("gnu" | "__gnu__", "offset" | "__offset__") => &mut offset_tokens,
                _ if allow_unsupported => {
                    unsupported = true;
                    at += name_len;
                    if parameters
                        .get(at)
                        .is_some_and(|t| t.is_punct(Punct::LParen))
                    {
                        let end = scan_balanced_embed_clause(parameters, at + 1, parameter)?;
                        at = end + 1;
                    }
                    continue;
                }
                _ => return Err(parameter.err("unsupported embed parameter").into()),
            };
            if slot.is_some() {
                return Err(parameter.err("duplicate embed parameter").into());
            }
            at += name_len;
            if parameters
                .get(at)
                .is_none_or(|t| !t.is_punct(Punct::LParen))
            {
                return Err(parameter
                    .err("expected parenthesized embed parameter")
                    .into());
            }
            let start = at + 1;
            let end = scan_balanced_embed_clause(parameters, start, parameter)?;
            *slot = Some(parameters[start..end].to_vec());
            at = end + 1;
        }

        let evaluate = |tokens: &[PPToken], name| {
            eval_embed_count(
                Eval::new(pp, current_src, tokens, anchor, depth),
                name,
                live,
            )
        };
        let limit = limit_tokens
            .map(|tokens| {
                evaluate(&tokens, "limit").map(|n| usize::try_from(n).unwrap_or(usize::MAX))
            })
            .transpose()?;
        let offset = offset_tokens
            .map(|tokens| evaluate(&tokens, "gnu::offset"))
            .transpose()?
            .unwrap_or(0);
        Ok((
            Self { limit, offset, prefix, suffix, if_empty },
            unsupported,
        ))
    }
}

fn scan_balanced_embed_clause(
    parameters: &[PPToken],
    start: usize,
    parameter: &PPToken,
) -> Result<usize> {
    let mut at = start;
    let mut closers = vec![Punct::RParen];
    while let Some(token) = parameters.get(at) {
        match token.punct() {
            Some(Punct::LParen) => closers.push(Punct::RParen),
            Some(Punct::LBracket) => closers.push(Punct::RBracket),
            Some(Punct::LBrace) => closers.push(Punct::RBrace),
            Some(p @ (Punct::RParen | Punct::RBracket | Punct::RBrace)) => {
                if closers.pop() != Some(p) {
                    return Err(token.err("unbalanced embed parameter").into());
                }
            }
            _ => {}
        }
        if closers.is_empty() {
            return Ok(at);
        }
        at += 1;
    }
    Err(parameter.err("unterminated embed parameter").into())
}

fn eval_embed_count(eval: Eval<'_, '_>, name: &str, live: bool) -> Result<u64> {
    let anchor = eval.tokens.first().unwrap_or(eval.anchor);
    if let Some(t) = eval
        .tokens
        .iter()
        .find(|t| t.kind == PPKind::Ident && t.text == "defined")
    {
        return Err(t
            .err(format!("`defined` is not permitted in embed {name}"))
            .into());
    }
    let value = eval.parse(live)?;
    if live && !value.is_unsigned() && (value.bits() as i64) < 0 {
        return Err(anchor.err(format!("negative embed {name}")).into());
    }
    if live && name == "gnu::offset" && value.bits() > i64::MAX as u64 {
        return Err(anchor.err("embed gnu::offset argument is too large").into());
    }
    Ok(value.bits())
}

#[derive(Clone, Copy)]
enum EmbedAvailability {
    NotFound = 0,
    Found = 1,
    Empty = 2,
}

fn open_embed_slice(path: &Path, params: &EmbedParams) -> std::io::Result<Option<fs::File>> {
    let mut file = open_readable_file(path)?;
    if params.limit == Some(0) {
        return Ok(None);
    }
    if params.offset != 0 {
        let metadata = file.metadata()?;
        if metadata.is_file() && params.offset >= metadata.len() {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(params.offset))?;
    }
    Ok(Some(file))
}

fn probe_embed_resource(path: &Path, params: &EmbedParams) -> EmbedAvailability {
    let mut file = match open_embed_slice(path, params) {
        Ok(Some(file)) => file,
        Ok(None) => return EmbedAvailability::Empty,
        Err(_) => return EmbedAvailability::NotFound,
    };
    let mut byte = [0u8; 1];
    loop {
        match file.read(&mut byte) {
            Ok(0) => return EmbedAvailability::Empty,
            Ok(_) => return EmbedAvailability::Found,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return EmbedAvailability::NotFound,
        }
    }
}

// N3220 6.10.4: one resource byte maps to one unsigned-char value.
fn read_embed_resource(path: &Path, params: &EmbedParams, anchor: &PPToken) -> Result<Vec<u8>> {
    let max = params.limit.unwrap_or(usize::MAX);
    let mut bytes = Vec::new();
    open_embed_slice(path, params)
        .and_then(|file| match file {
            Some(file) => file.take(max as u64).read_to_end(&mut bytes),
            None => Ok(0),
        })
        .map_err(|e| anchor.err(format!("cannot read embed resource: {e}")))?;
    Ok(bytes)
}

fn emit_embed_tokens(bytes: &[u8], params: EmbedParams, anchor: &PPToken) -> Vec<PPToken> {
    if bytes.is_empty() {
        return params.if_empty.unwrap_or_default();
    }
    let suffix = params.suffix.unwrap_or_default();
    let mut result = params.prefix.unwrap_or_default();
    result.reserve(bytes.len() * 2 - 1 + suffix.len());
    let ws = anchor.ws;
    let span = &anchor.span;
    for (i, &byte) in bytes.iter().enumerate() {
        if i != 0 {
            result.push(PPToken {
                spelling: None,
                text: ",".into(),
                kind: PPKind::Punct,
                nl: false,
                ws,
                span: span.clone(),
                hs: HideSet::default(),
            });
        }
        result.push(PPToken {
            spelling: None,
            text: byte.to_string(),
            kind: PPKind::PPNumber,
            nl: false,
            ws,
            span: span.clone(),
            hs: HideSet::default(),
        });
    }
    result.extend(suffix);
    result
}

/// An `#if` value: 6.10.1p6 does all arithmetic in `intmax_t`/`uintmax_t`
/// (i64/u64 here), and the usual arithmetic conversions at that width reduce
/// to "unsigned wins".
#[derive(Clone, Copy)]
enum PPInt {
    Signed(i64),
    Unsigned(u64),
}

impl PPInt {
    fn truthy(self) -> bool {
        self.bits() != 0
    }

    /// the raw two's-complement bits — the representation both signednesses
    /// share, so most operators can work on it directly
    fn bits(self) -> u64 {
        match self {
            PPInt::Signed(v) => v as u64,
            PPInt::Unsigned(v) => v,
        }
    }

    fn is_unsigned(self) -> bool {
        matches!(self, PPInt::Unsigned(_))
    }

    /// tag `bits` with a signedness
    fn of(unsigned: bool, bits: u64) -> PPInt {
        if unsigned {
            PPInt::Unsigned(bits)
        } else {
            PPInt::Signed(bits as i64)
        }
    }
}

fn checked_shift(op: &PPToken, r: PPInt) -> Result<u32> {
    if (!r.is_unsigned() && (r.bits() as i64) < 0) || r.bits() >= 64 {
        return Err(op
            .err("shift count out of range in `#if` expression")
            .into());
    }
    Ok(r.bits() as u32)
}

#[derive(Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

impl BinOp {
    /// Result signedness under the usual arithmetic conversions at `intmax_t`
    /// width (N3220 6.10.2p6, 6.5.15): shifts keep the left operand's type,
    /// comparisons produce signed `intmax_t`, and other ops are unsigned iff
    /// either operand is unsigned.
    fn result_unsigned(self, l: PPInt, r: PPInt) -> bool {
        match self {
            Self::Shl | Self::Shr => l.is_unsigned(),
            Self::Eq | Self::Ne | Self::Lt | Self::Gt | Self::Le | Self::Ge => false,
            Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Div
            | Self::Rem
            | Self::BitAnd
            | Self::BitOr
            | Self::BitXor => l.is_unsigned() || r.is_unsigned(),
        }
    }

    /// Evaluate a binary operator. When `live` is false (unevaluated side of
    /// `?:`, `&&`, or `||`), returns a zero with the exact result signedness
    /// without diagnosing value errors.
    fn eval(self, op: &PPToken, l: PPInt, r: PPInt, live: bool) -> Result<PPInt> {
        let res_unsigned = self.result_unsigned(l, r);
        if !live {
            return Ok(PPInt::of(res_unsigned, 0));
        }
        let cmp_unsigned = l.is_unsigned() || r.is_unsigned();
        let ord = || {
            if cmp_unsigned {
                l.bits().cmp(&r.bits())
            } else {
                (l.bits() as i64).cmp(&(r.bits() as i64))
            }
        };

        // Two's-complement wrapping arithmetic is signedness-agnostic on raw
        // bits; only division, remainder, right shift, and ordering split.
        Ok(match self {
            Self::Add => PPInt::of(res_unsigned, l.bits().wrapping_add(r.bits())),
            Self::Sub => PPInt::of(res_unsigned, l.bits().wrapping_sub(r.bits())),
            Self::Mul => PPInt::of(res_unsigned, l.bits().wrapping_mul(r.bits())),
            Self::Div => {
                if r.bits() == 0 {
                    return Err(op.err("division by zero in `#if` expression").into());
                }
                let bits = if res_unsigned {
                    l.bits() / r.bits()
                } else {
                    (l.bits() as i64).wrapping_div(r.bits() as i64) as u64
                };
                PPInt::of(res_unsigned, bits)
            }
            Self::Rem => {
                if r.bits() == 0 {
                    return Err(op.err("division by zero in `#if` expression").into());
                }
                let bits = if res_unsigned {
                    l.bits() % r.bits()
                } else {
                    (l.bits() as i64).wrapping_rem(r.bits() as i64) as u64
                };
                PPInt::of(res_unsigned, bits)
            }
            Self::BitAnd => PPInt::of(res_unsigned, l.bits() & r.bits()),
            Self::BitOr => PPInt::of(res_unsigned, l.bits() | r.bits()),
            Self::BitXor => PPInt::of(res_unsigned, l.bits() ^ r.bits()),
            Self::Shl => {
                let n = checked_shift(op, r)?;
                PPInt::of(res_unsigned, l.bits() << n)
            }
            Self::Shr => {
                let n = checked_shift(op, r)?;
                let bits = if res_unsigned {
                    l.bits() >> n
                } else {
                    ((l.bits() as i64) >> n) as u64
                };
                PPInt::of(res_unsigned, bits)
            }
            Self::Eq => PPInt::Signed(ord().is_eq() as i64),
            Self::Ne => PPInt::Signed(ord().is_ne() as i64),
            Self::Lt => PPInt::Signed(ord().is_lt() as i64),
            Self::Gt => PPInt::Signed(ord().is_gt() as i64),
            Self::Le => PPInt::Signed(ord().is_le() as i64),
            Self::Ge => PPInt::Signed(ord().is_ge() as i64),
        })
    }
}

/// C `#if` infix operators (a conditional-expression, so no comma or
/// assignment), parsed once from a preprocessing token.
#[derive(Clone, Copy)]
enum InfixOp {
    Ternary,
    LogOr,
    LogAnd,
    Bin(BinOp),
}

impl InfixOp {
    fn from_token(tok: &PPToken) -> Option<Self> {
        Some(match tok.punct()? {
            Punct::Question => Self::Ternary,
            Punct::PipePipe => Self::LogOr,
            Punct::AmpAmp => Self::LogAnd,
            Punct::Pipe => Self::Bin(BinOp::BitOr),
            Punct::Caret => Self::Bin(BinOp::BitXor),
            Punct::Amp => Self::Bin(BinOp::BitAnd),
            Punct::EqEq => Self::Bin(BinOp::Eq),
            Punct::BangEq => Self::Bin(BinOp::Ne),
            Punct::Lt => Self::Bin(BinOp::Lt),
            Punct::Gt => Self::Bin(BinOp::Gt),
            Punct::LtEq => Self::Bin(BinOp::Le),
            Punct::GtEq => Self::Bin(BinOp::Ge),
            Punct::LtLt => Self::Bin(BinOp::Shl),
            Punct::GtGt => Self::Bin(BinOp::Shr),
            Punct::Plus => Self::Bin(BinOp::Add),
            Punct::Minus => Self::Bin(BinOp::Sub),
            Punct::Star => Self::Bin(BinOp::Mul),
            Punct::Slash => Self::Bin(BinOp::Div),
            Punct::Percent => Self::Bin(BinOp::Rem),
            _ => return None,
        })
    }

    fn bp(self) -> u8 {
        match self {
            Self::Ternary => 1,
            Self::LogOr => 2,
            Self::LogAnd => 3,
            Self::Bin(BinOp::BitOr) => 4,
            Self::Bin(BinOp::BitXor) => 5,
            Self::Bin(BinOp::BitAnd) => 6,
            Self::Bin(BinOp::Eq | BinOp::Ne) => 7,
            Self::Bin(BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge) => 8,
            Self::Bin(BinOp::Shl | BinOp::Shr) => 9,
            Self::Bin(BinOp::Add | BinOp::Sub) => 10,
            Self::Bin(BinOp::Mul | BinOp::Div | BinOp::Rem) => 11,
        }
    }
}

/// tighter than every infix operator: a unary operand is one atom
const UNARY_BP: u8 = 12;

/// A Pratt parser/folder for `#if` controlling expressions, run over the
/// already-`defined`-resolved, macro-expanded directive line.
struct Eval<'t, 'p> {
    pp: &'t Preprocessor<'p>,
    current_src: SourceId,
    tokens: &'t [PPToken],
    pos: usize,
    // A macro replacement can leave the controlling expression empty.
    anchor: &'t PPToken,
    depth: usize,
}

impl<'t, 'p> Eval<'t, 'p> {
    fn new(
        pp: &'t Preprocessor<'p>,
        current_src: SourceId,
        tokens: &'t [PPToken],
        anchor: &'t PPToken,
        depth: usize,
    ) -> Self {
        Self { pp, current_src, tokens, pos: 0, anchor, depth }
    }

    fn parse(mut self, live: bool) -> Result<PPInt> {
        let value = self.expr(0, live)?;
        if let Some(t) = self.peek() {
            return Err(t.err("unexpected token in `#if` expression").into());
        }
        Ok(value)
    }

    fn peek(&self) -> Option<&'t PPToken> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'t PPToken> {
        let t = self.tokens.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn end_err(&self) -> anyhow::Error {
        self.anchor.err("`#if` expression ends unexpectedly").into()
    }

    fn expect(&mut self, p: Punct) -> Result<()> {
        match self.next() {
            Some(t) if t.is_punct(p) => Ok(()),
            Some(t) => Err(t
                .err(format!("expected `{}` in `#if` expression", p.as_ref()))
                .into()),
            None => Err(self.end_err()),
        }
    }

    fn take_balanced_parens(&mut self, op: &PPToken) -> Result<&'t [PPToken]> {
        self.expect(Punct::LParen)?;
        let start = self.pos;
        let mut depth: usize = 1;
        while let Some(tok) = self.next() {
            if tok.is_punct(Punct::LParen) {
                depth += 1;
            } else if tok.is_punct(Punct::RParen) {
                depth -= 1;
                if depth == 0 {
                    return Ok(&self.tokens[start..self.pos - 1]);
                }
            }
        }
        Err(op
            .err(format!("unterminated `{}` expression", op.text))
            .into())
    }

    fn eval_has_include(&mut self, op: &PPToken, live: bool) -> Result<PPInt> {
        self.eval_has_include_next(op, live, false)
    }

    // `__has_include_next` resumes the search after the directory the
    // current file was found in, like `#include_next` (`find_include`).
    fn eval_has_include_next(&mut self, op: &PPToken, live: bool, next: bool) -> Result<PPInt> {
        let inner = self.take_balanced_parens(op)?;
        let (header, trailing) = Preprocessor::header_operand(op, inner)?;
        if let Some(extra) = trailing.first() {
            return Err(extra.err(format!("extra tokens in `{}`", op.text)).into());
        }
        let (path, _) = self.pp.find_include(self.current_src, &header, next);
        let found = live && (is_builtin_path(&path) || open_readable_file(&path).is_ok());
        Ok(PPInt::Signed(found as i64))
    }

    fn eval_has_embed(&mut self, op: &PPToken, live: bool) -> Result<PPInt> {
        let inner = self.take_balanced_parens(op)?;
        let (path, param_tokens) = self
            .pp
            .resolve_header_operand(self.current_src, op, inner)?;
        let parsed = EmbedParams::parse_query(
            param_tokens,
            op,
            self.pp,
            self.current_src,
            self.depth,
            live,
        )?;
        let avail = match parsed {
            EmbedQueryParams::Unsupported => EmbedAvailability::NotFound,
            EmbedQueryParams::Supported(params) if live => probe_embed_resource(&path, &params),
            EmbedQueryParams::Supported(_) => EmbedAvailability::NotFound,
        };
        Ok(PPInt::Signed(avail as i64))
    }

    fn eval_has_c_attribute(&mut self, op: &PPToken) -> Result<PPInt> {
        let inner = self.take_balanced_parens(op)?;
        Ok(PPInt::Signed(directive::has_attribute_value(op, inner)?))
    }

    fn eval_has_builtin(&mut self, op: &PPToken) -> Result<PPInt> {
        let inner = self.take_balanced_parens(op)?;
        Ok(PPInt::Signed(directive::has_builtin_value(
            op,
            inner,
            self.pp.mode,
        )?))
    }

    /// Fold an expression whose operators all bind at least as tightly as
    /// `min_bp`. `live` is false inside unevaluated operands (the untaken arm
    /// of `?:`, the short-circuited side of `&&`/`||`): parsing continues but
    /// value errors like division by zero must not fire there.
    fn expr(&mut self, min_bp: u8, live: bool) -> Result<PPInt> {
        if self.depth >= MAX_IF_EXPR_DEPTH {
            return Err(self
                .peek()
                .unwrap_or(self.anchor)
                .err(format!(
                    "`#if` expression nesting exceeds {MAX_IF_EXPR_DEPTH}"
                ))
                .into());
        }
        self.depth += 1;
        let result = self.expr_inner(min_bp, live);
        self.depth -= 1;
        result
    }

    fn expr_inner(&mut self, min_bp: u8, live: bool) -> Result<PPInt> {
        let mut lhs = self.atom(live)?;

        while let Some(t) = self.peek() {
            let Some(op) = InfixOp::from_token(t) else {
                break;
            };
            let bp = op.bp();
            if bp < min_bp {
                break;
            }
            self.pos += 1;

            lhs = match op {
                InfixOp::Ternary => {
                    let cond = lhs.truthy();
                    let mid = self.expr(0, live && cond)?;
                    self.expect(Punct::Colon)?;
                    // right-associative: the else-arm reparses at the same bp
                    let els = self.expr(bp, live && !cond)?;
                    PPInt::of(
                        mid.is_unsigned() || els.is_unsigned(),
                        if cond { mid.bits() } else { els.bits() },
                    )
                }
                InfixOp::LogOr => {
                    let rhs = self.expr(bp + 1, live && !lhs.truthy())?;
                    PPInt::Signed((lhs.truthy() || rhs.truthy()) as i64)
                }
                InfixOp::LogAnd => {
                    let rhs = self.expr(bp + 1, live && lhs.truthy())?;
                    PPInt::Signed((lhs.truthy() && rhs.truthy()) as i64)
                }
                InfixOp::Bin(bin) => {
                    let rhs = self.expr(bp + 1, live)?;
                    bin.eval(t, lhs, rhs, live)?
                }
            };
        }

        Ok(lhs)
    }

    fn atom(&mut self, live: bool) -> Result<PPInt> {
        let Some(t) = self.next() else {
            return Err(self.end_err());
        };

        if let Some(p) = t.punct() {
            return match p {
                Punct::LParen => {
                    let value = self.expr(0, live)?;
                    self.expect(Punct::RParen)?;
                    Ok(value)
                }
                Punct::Plus => self.expr(UNARY_BP, live),
                Punct::Minus => {
                    let v = self.expr(UNARY_BP, live)?;
                    Ok(PPInt::of(v.is_unsigned(), v.bits().wrapping_neg()))
                }
                Punct::Bang => Ok(PPInt::Signed(!self.expr(UNARY_BP, live)?.truthy() as i64)),
                Punct::Tilde => {
                    let v = self.expr(UNARY_BP, live)?;
                    Ok(PPInt::of(v.is_unsigned(), !v.bits()))
                }
                _ => Err(t.err("expected a value in `#if` expression").into()),
            };
        }

        match t.kind {
            PPKind::PPNumber => {
                let (value, unsigned) = t.convert_pp_int()?;
                // an unsuffixed constant above intmax range lives as uintmax:
                // exact for hex/octal (6.4.4.1's ladder); for decimal C calls
                // it untypable, and we take gcc's reading
                Ok(PPInt::of(unsigned || value > i64::MAX as u64, value))
            }
            PPKind::CharConst => {
                let (value, enc) = t.convert_char_const_value(self.pp.mode)?;
                Ok(match enc {
                    CharEnc::Plain | CharEnc::Wide => PPInt::Signed(value as i64),
                    CharEnc::Utf8 => PPInt::Unsigned(u64::from(value as u8)),
                    CharEnc::Utf16 => PPInt::Unsigned(u64::from(value as u16)),
                    CharEnc::Utf32 => PPInt::Unsigned(u64::from(value as u32)),
                })
            }
            PPKind::Ident => match t.text.as_str() {
                // 6.10.1p6: boolean literals (C23; before it `true` is an
                // ordinary identifier); p13: every identifier that survives
                // expansion evaluates as 0
                "true" => Ok(PPInt::Signed((self.pp.mode.std >= Std::C23) as i64)),
                "false" => Ok(PPInt::Signed(0)),
                "defined" => Err(t
                    .err(if t.hs.is_empty() {
                        "expected an identifier after `defined`"
                    } else {
                        "`defined` produced by macro expansion"
                    })
                    .into()),
                "__has_include" => self.eval_has_include(t, live),
                "__has_include_next" => self.eval_has_include_next(t, live, true),
                "__has_embed" => self.eval_has_embed(t, live),
                "__has_c_attribute" | "__has_attribute" => self.eval_has_c_attribute(t),
                "__has_builtin" => self.eval_has_builtin(t),
                _ => Ok(PPInt::Signed(0)),
            },
            _ => Err(t.err("unexpected token in `#if` expression").into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::TokenKind;
    use super::*;

    /// Run the full phase-1..4 pipeline (splice, comments, tokenize,
    /// directives + macro expansion) over a source string.
    fn try_preprocess_str(s: &str) -> Result<Vec<PPToken>> {
        let sm = SourceManager::new();
        let src = sm.add_source(s, std::path::PathBuf::from("test.c"));
        let mut out = Vec::new();
        Preprocessor::new(&sm, LangMode::default()).run_file(src, 0, &mut out)?;
        Ok(out)
    }

    fn preprocess_str(s: &str) -> Vec<PPToken> {
        try_preprocess_str(s).unwrap()
    }

    fn texts(tokens: &[PPToken]) -> Vec<&str> {
        tokens.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn angle_include_after_macro_expansion() {
        let source = format!(
            "#define H <{}/c_test_files/preprocessor/pp_include_twice.h>\n#include H\n",
            env!("CARGO_MANIFEST_DIR")
        );
        assert_eq!(texts(&preprocess_str(&source)), ["x", "+=", "21", ";"]);
    }

    #[test]
    fn pragma_once_by_canonical_path() {
        // `./` spelling of the same file must not re-include it.
        let dir = env!("CARGO_MANIFEST_DIR");
        let source = format!(
            "#include \"{dir}/c_test_files/preprocessor/pp_pragma_once.h\"\n\
             #include \"{dir}/c_test_files/preprocessor/./pp_pragma_once.h\"\n"
        );
        assert_eq!(texts(&preprocess_str(&source)), ["x", "+=", "21", ";"]);
    }

    #[test]
    fn directive_diagnostics_have_spans() {
        for source in [
            "#123\n",
            "#line\n",
            "#line 0\n",
            "#line 10 L\"wide\"\n",
            "#undef __LINE__\n",
            "#define __STDC__ 0\n",
            "#if defined\n#endif\n",
            "#define D defined\n#if D X\n#endif\n",
        ] {
            let error = try_preprocess_str(source).unwrap_err();
            assert!(
                error.downcast_ref::<crate::diagnostic::Error>().is_some(),
                "{source}: {error}"
            );
        }
        assert!(preprocess_str("#\n%:\n#pragma unknown\n#pragma STDC FP_CONTRACT ON\n").is_empty());
    }

    #[test]
    fn expression_depth_is_bounded() {
        for (prefix, suffix) in [("(", ")"), ("!", ""), ("1?1:", "")] {
            let source = format!(
                "#if {}1{}\n#endif\n",
                prefix.repeat(50_000),
                suffix.repeat(50_000)
            );
            let err = try_preprocess_str(&source).unwrap_err();
            assert!(err.to_string().contains("nesting exceeds"), "{err}");
            assert!(err.downcast_ref::<crate::diagnostic::Error>().is_some());
        }
    }

    #[test]
    fn conditional_feature_macros_are_undefined_in_every_mode() {
        // 6.10.8.3: chellsey implements complex types, variable length
        // arrays and atomics, and glibc provides `<threads.h>`, so no
        // `__STDC_NO_*__` macro is defined, in any mode
        for spelling in ["c11", "c17", "gnu11", "gnu17", "c23", "gnu23"] {
            let mode: LangMode = spelling.parse().unwrap();
            let sm = SourceManager::new();
            let src = sm.add_source(
                "#if !defined __STDC_NO_COMPLEX__ && !defined __STDC_NO_ATOMICS__ && \\\n                 !defined __STDC_NO_VLA__ && !defined __STDC_NO_THREADS__\n
yes\n#endif\n",
                std::path::PathBuf::from("test.c"),
            );
            let mut pp = Preprocessor::new(&sm, mode);
            let mut out = Vec::new();
            pp.run_file(src, 0, &mut out).unwrap();
            assert_eq!(texts(&out), ["yes"], "{spelling}");
            for name in [
                "__STDC_NO_COMPLEX__",
                "__STDC_NO_VLA__",
                "__STDC_NO_ATOMICS__",
                "__STDC_NO_THREADS__",
            ] {
                assert!(!pp.macros.contains_key(name), "{spelling}: {name}");
            }
        }
        // the -dM dump (which runs the built-in target macros) claims
        // Annex F and G conformance as gcc's preincluded <stdc-predef.h>
        // does, token for token
        let path =
            std::env::temp_dir().join(format!("chellsey-pp-feature-{}.c", std::process::id()));
        std::fs::write(&path, "int x;\n").unwrap();
        let sm = SourceManager::new();
        let dump = super::super::Lexer::new(&sm, "c17".parse().unwrap())
            .dump_macros(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(!dump.contains("__STDC_NO_COMPLEX__"), "{dump}");
        assert!(dump.contains("#define __GCC_IEC_559_COMPLEX 2"), "{dump}");
        assert!(
            dump.contains("#define __STDC_IEC_559_COMPLEX__ 1"),
            "{dump}"
        );
        assert!(
            dump.contains("#define __STDC_IEC_60559_COMPLEX__ 201404L"),
            "{dump}"
        );
        assert!(dump.contains("#define __SIZEOF_INT128__ 16"), "{dump}");
    }

    #[test]
    fn predefined_line_at_invocation() {
        let result = preprocess_str("#define L __LINE__\nL\nL\n");
        assert_eq!(texts(&result), ["2", "3"]);
    }

    #[test]
    fn skipped_directives_and_elifndef() {
        let result = preprocess_str(
            "#if 0\n#if ignored\n#else junk\n#endif junk\n#elifndef MISSING\nyes\n#elifdef ignored junk\nno\n#endif\n",
        );
        assert_eq!(texts(&result), ["yes"]);
    }

    #[test]
    fn define_and_expand() {
        let result = preprocess_str(
            "#define TIMES(a, b) ((a) * (b))\n#define SIX TIMES(2, 3)\nint x = SIX;\n",
        );

        #[rustfmt::skip]
        assert_eq!(
            texts(&result),
            ["int", "x", "=", "(", "(", "2", ")", "*", "(", "3", ")", ")", ";"]
        );
    }

    #[test]
    fn define_undef() {
        let result = preprocess_str("#define A 1\nA\n#undef A\nA\n");
        assert_eq!(texts(&result), ["1", "A"]);
    }

    #[test]
    fn define_terminates() {
        // hide sets, end to end: the painted survivor stays put
        let result = preprocess_str("#define x x\nx\n");
        assert_eq!(texts(&result), ["x"]);
        assert!(result[0].hs.hides("x"));
    }

    #[test]
    fn ifdef_and_ifndef() {
        let src = "#define A\n#ifdef A\nyes\n#endif\n#ifdef B\nno\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["yes"]);
        assert_eq!(texts(&preprocess_str("#ifndef B\nyes\n#endif\n")), ["yes"]);
    }

    #[test]
    fn include_guard() {
        // the classic pattern, twice over: the second copy is fully skipped
        let src = "#ifndef H\n#define H\nint x;\n#endif\n\
                   #ifndef H\nint y;\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["int", "x", ";"]);
    }

    #[test]
    fn elif_chains() {
        let src = "#if 0\na\n#elif 0\nb\n#elif 1\nc\n#else\nd\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["c"]);
        // once a branch is taken, later true branches stay dead
        let src = "#if 1\na\n#elif 1\nb\n#else\nc\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["a"]);
        let src = "#if 0\na\n#else\nb\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["b"]);
    }

    #[test]
    fn skipped_groups_are_inert() {
        // 6.10.1p7: nothing in a dead branch is evaluated, expanded, defined,
        // or even understood — only the conditional nesting is tracked
        let src = "#if 0\n\
                   #pragma junk\n\
                   #error nope\n\
                   #define X 1\n\
                   1/0\n\
                   #if UNDEFINED_JUNK / 0\ndeep\n#elif 1\ndeeper\n#endif\n\
                   #endif\n\
                   X\n";
        assert_eq!(texts(&preprocess_str(src)), ["X"]);
    }

    #[test]
    fn if_evaluator() {
        for (e, want) in [
            ("1 + 2 * 3 == 7", true),
            ("(1 + 2) * 3 == 7", false),
            ("10 % 4 == 2 && 10 / 4 == 2", true),
            // shifts are left-associative and bind tighter than comparison
            ("1 << 2 << 3 == 32", true),
            ("-1 < 0", true),
            // usual arithmetic conversions: -1 converts to huge unsigned
            ("-1 < 0u", false),
            ("-1 / 2u == 0x7FFFFFFFFFFFFFFF", true),
            ("0xFFFFFFFFFFFFFFFF == -1", true),
            ("-7 / 2 == -3 && -7 % 2 == -1", true),
            ("~0 == -1", true),
            ("'A' == 65", true),
            ("!0 && !!5", true),
            // untaken arms and short-circuited sides are not evaluated
            ("0 ? 1/0 : 2", true),
            ("1 || 1/0", true),
            ("0 && 1/0", false),
            // ?: is right-associative: 1 ? 0 : (…), not (1 ? 0 : 1) ? 1 : 1
            ("1 ? 0 : 1 ? 1 : 1", false),
            // == binds tighter than |
            ("(2 | 1 == 3) == 2", true),
            ("true && !false", true),
            // 6.10.1p13: unknown identifiers evaluate as 0
            ("garbage + 1 == 1", true),
        ] {
            let r = try_preprocess_str(&format!("#if {e}\nT\n#endif\n"))
                .unwrap_or_else(|err| panic!("`#if {e}` errored: {err}"));
            assert_eq!(!r.is_empty(), want, "`#if {e}` should be {want}");
        }
    }

    #[test]
    fn if_defined_and_macros() {
        let src = "#define FOO 10\n\
                   #if defined FOO && FOO > 5\na\n#endif\n\
                   #if defined(BAR) || FOO == 10\nb\n#endif\n\
                   #if !defined BAR && !defined(FOO)\nc\n#endif\n\
                   #undef FOO\n\
                   #if defined FOO\nd\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["a", "b"]);
    }

    #[test]
    fn cond_errors() {
        for src in [
            "#endif\n",
            "#else\n",
            "#elif 1\n",
            "#if 1\n#else\n#else\n#endif\n",
            "#if 1\n#else\n#elif 0\n#endif\n",
            "#if 1\n",
            "#if 1\n#endif junk\n",
            "#if 0\n#else junk\n#endif\n",
            "#ifdef\n#endif\n",
            "#ifdef A B\n#endif\n",
            "#if\n#endif\n",
            "#if 1/0\n#endif\n",
            "#if (1\n#endif\n",
            "#if 1 +\n#endif\n",
            "#if 1 2\n#endif\n",
            "#if 1 , 2\n#endif\n",
            "#if defined\n#endif\n",
            "#if defined(A\n#endif\n",
            "#if 1.5\n#endif\n",
            "#if \"s\"\n#endif\n",
            "#if 1 << 64\n#endif\n",
            "#if __has_include\n#endif\n",
            "#if __has_include_next\n#endif\n",
            "#if __has_include_next()\n#endif\n",
            "#if __has_include_next(\"a.h\" extra)\n#endif\n",
            "#define __has_include_next 1\n",
            "#undef __has_include_next\n",
            "#if __has_include()\n#endif\n",
            "#if __has_include(\"a.h\" extra)\n#endif\n",
            "#if __has_include(\"a.h\"\n#endif\n",
            "#if __has_embed\n#endif\n",
            "#if __has_embed()\n#endif\n",
            "#if __has_embed(\"a.bin\" limit(1) limit(1))\n#endif\n",
            "#if __has_embed(\"a.bin\" limit(-1))\n#endif\n",
            "#if __has_embed(\"a.bin\" limit(defined X))\n#endif\n",
            "#if __has_embed(\"a.bin\" 123)\n#endif\n",
            "#if __has_c_attribute\n#endif\n",
            "#if __has_c_attribute()\n#endif\n",
            "#if __has_c_attribute(123)\n#endif\n",
            "#if __has_c_attribute(a b)\n#endif\n",
            "#if __has_c_attribute(a::b::c)\n#endif\n",
            "#define __has_include 1\n",
            "#undef __has_include\n",
            "#define __has_embed 1\n",
            "#undef __has_embed\n",
            "#define __has_c_attribute 1\n",
            "#undef __has_c_attribute\n",
            "#if __has_attribute\n#endif\n",
            "#if __has_attribute()\n#endif\n",
            "#if __has_attribute(123)\n#endif\n",
            "#if __has_attribute(a b)\n#endif\n",
            "#if __has_attribute(a::b::c)\n#endif\n",
            "#define __has_attribute 1\n",
            "#undef __has_attribute\n",
            "#if __has_builtin\n#endif\n",
            "#if __has_builtin()\n#endif\n",
            "#if __has_builtin(123)\n#endif\n",
            "#if __has_builtin(a b)\n#endif\n",
            "#define __has_builtin 1\n",
            "#undef __has_builtin\n",
        ] {
            assert!(
                try_preprocess_str(src).is_err(),
                "`{}` should be rejected",
                src.escape_debug()
            );
        }
    }

    /// C23 6.10.5.5 EXAMPLE 3 (the parts without `#`/`##`) — the canonical
    /// hide-set torture test: self-reference (`f`, `z`), reference through
    /// other macros (`g` → `f`, `t`, `m(m)`), a body with an unbalanced paren
    /// (`h`), commas produced by expansion *not* splitting arguments (`w`),
    /// invocations formed across splice boundaries (`h 5)`, `t(...)(1)`), and
    /// lazy bodies observing `#undef`/redefinition (`x`).
    ///
    /// The standard prints the expected expansion:
    /// ```c
    /// f(2 * (y+1)) + f(2 * (f(2 * (z[0])))) % f(2 * (0)) + t(1);
    /// f(2 * (2+(3,4)-0,1)) | f(2 * (~ 5)) & f(2 * (0,1))^m(0,1);
    /// ```
    ///
    /// The snapshot holds the rendered token stream (nl/ws-flag spacing, so
    /// whitespace is approximate) followed by every token with its hide set.
    #[test]
    fn expansion_torture() {
        let result = preprocess_str(
            "#define x 3\n\
             #define f(a) f(x * (a))\n\
             #undef x\n\
             #define x 2\n\
             #define g f\n\
             #define z z[0]\n\
             #define h g(~\n\
             #define m(a) a(w)\n\
             #define w 0,1\n\
             #define t(a) a\n\
             f(y+1) + f(f(z)) % t(t(g)(0) + t)(1);\n\
             g(x+(3,4)-w) | h 5) & m(f)^m(m);\n",
        );

        let mut rendered = String::new();
        for t in &result {
            if t.nl {
                rendered.push('\n');
            } else if t.ws {
                rendered.push(' ');
            }
            rendered.push_str(&t.text);
        }

        let listing: Vec<String> = result.iter().map(|t| format!("{t:?}")).collect();
        insta::assert_snapshot!(format!(
            "{}\n\n{}",
            rendered.trim_start(),
            listing.join("\n")
        ));
    }

    #[test]
    fn line_directive_and_file_macro() {
        let src = "\
__LINE__ __FILE__
#line 100 \"virtual.c\"
__LINE__ __FILE__
__LINE__
#line 200
__LINE__ __FILE__
#line 1'000 \"sep.c\"
__LINE__ __FILE__
#define N 50
#define F \"macro.c\"
#line N F
__LINE__ __FILE__
#define HERE_LINE __LINE__
#define HERE_FILE __FILE__
HERE_LINE HERE_FILE
#if __LINE__ == 54 && defined(__FILE__)
ok
#endif
#if 0
#line 999 \"ignored.c\"
#endif
__LINE__ __FILE__
#line \\
77
__LINE__
#line 88 /*
*/
__LINE__
";
        let toks = preprocess_str(src);
        assert_eq!(
            texts(&toks),
            [
                "1",
                "\"test.c\"",
                "100",
                "\"virtual.c\"",
                "101",
                "200",
                "\"virtual.c\"",
                "1000",
                "\"sep.c\"",
                "50",
                "\"macro.c\"",
                "53",
                "\"macro.c\"",
                "ok",
                "60",
                "\"macro.c\"",
                "77",
                "88",
            ]
        );
        assert_eq!(toks[1].kind, PPKind::StrLit);
        assert_eq!(toks[3].kind, PPKind::StrLit);

        // Verify `__FILE__` promotes and participates in phase-6 concatenation.
        let promoted = super::super::promote_all(
            preprocess_str("#line 1 \"dir\\\\file.c\"\n__FILE__ \":1\"\n"),
            LangMode::default(),
        )
        .unwrap();
        assert_eq!(promoted.len(), 1);
        assert!(matches!(
            &promoted[0].kind,
            TokenKind::StrLit { value, .. } if value == b"dir\\file.c:1"
        ));
    }

    fn with_temp_dir(name: &str, f: impl FnOnce(&Path)) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "chellsey-pp-{name}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&dir)));
        let _ = fs::remove_dir_all(&dir);
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    fn line_and_file_scoped_across_include() {
        with_temp_dir("line-file", |dir| {
            let inner = dir.join("inner.h");
            let outer = dir.join("outer.c");
            fs::write(
                &inner,
                "__LINE__ __FILE__\n#line 500 \"in_virtual.h\"\n__LINE__ __FILE__\n#define CALLER_FILE __FILE__\n#define CALLER_LINE __LINE__\n",
            )
            .unwrap();
            fs::write(
                &outer,
                "#line 100 \"out_virtual.c\"\n__LINE__ __FILE__\n#include \"inner.h\"\n__LINE__ __FILE__\nCALLER_LINE CALLER_FILE\n",
            )
            .unwrap();

            let sm = SourceManager::new();
            let toks = Preprocessor::new(&sm, LangMode::default())
                .process(&outer)
                .unwrap()
                .tokens;
            let inner_lit = quote_file_name(&fs::canonicalize(&inner).unwrap());
            assert_eq!(
                texts(&toks),
                [
                    "100",
                    "\"out_virtual.c\"",
                    "1",
                    inner_lit.as_str(),
                    "500",
                    "\"in_virtual.h\"",
                    "102",
                    "\"out_virtual.c\"",
                    "103",
                    "\"out_virtual.c\"",
                ]
            );
        });
    }

    #[test]
    fn diagnostics_report_physical_location_after_line_directive() {
        let sm = SourceManager::new();
        let src = sm.add_source(
            "#line 999 \"fake.c\"\n#error boom\n",
            PathBuf::from("real.c"),
        );
        let mut out = Vec::new();
        let err = Preprocessor::new(&sm, LangMode::default())
            .run_file(src, 0, &mut out)
            .unwrap_err();
        let diag = err.downcast_ref::<crate::diagnostic::Error>().unwrap();
        assert_eq!(sm.line_of_start(&diag.span), 2);
        assert_eq!(sm.path(src), Path::new("real.c"));
    }

    #[test]
    fn predefined_file_cannot_be_defined_or_undefined() {
        for bad in ["#define __FILE__ \"x\"\n", "#undef __FILE__\n"] {
            let err = try_preprocess_str(bad).unwrap_err();
            assert!(
                err.to_string()
                    .contains("predefined macro cannot be defined or undefined"),
                "{bad}: {err}"
            );
            assert!(err.downcast_ref::<crate::diagnostic::Error>().is_some());
        }
    }

    #[test]
    fn multiline_invocation_stops_at_directive() {
        let src = "\
#define ADD(a, b) ((a) + (b))
ADD(1,
    2)
ADD
(3, 4)
ADD(5
#define X 9
, 6)
X
";
        let toks = preprocess_str(src);
        assert_eq!(
            texts(&toks),
            [
                "(", "(", "1", ")", "+", "(", "2", ")", ")", "(", "(", "3", ")", "+", "(", "4",
                ")", ")", "ADD", "(", "5", ",", "6", ")", "9",
            ]
        );
    }

    #[test]
    fn macro_produced_hash_is_not_directive_and_skipped_include_is_not_opened() {
        let src = "\
#define HASH #
HASH define X 1
X
#if 0
#include \"does_not_exist_anywhere_12345.h\"
#endif
";
        assert_eq!(texts(&preprocess_str(src)), ["#", "define", "X", "1", "X"]);
    }

    #[test]
    fn conditionals_must_balance_within_one_file() {
        with_temp_dir("cond-balance", |dir| {
            let inc = dir.join("unbalanced.h");
            let main = dir.join("main.c");
            fs::write(&inc, "#if 1\nint a;\n").unwrap();
            fs::write(&main, "#include \"unbalanced.h\"\n#endif\n").unwrap();

            let sm = SourceManager::new();
            let err = Preprocessor::new(&sm, LangMode::default())
                .process(&main)
                .unwrap_err();
            assert!(
                err.to_string()
                    .contains("unterminated conditional directive")
            );
        });
    }

    #[test]
    fn civil_date_and_predefined_date_time_shape() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(59), (1970, 3, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(
            format_date_time(0),
            ("\"Jan  1 1970\"".to_owned(), "\"00:00:00\"".to_owned())
        );
        assert_eq!(
            format_date_time(11_016 * 86_400 + 23 * 3600 + 59 * 60 + 59),
            ("\"Feb 29 2000\"".to_owned(), "\"23:59:59\"".to_owned())
        );

        let toks = preprocess_str(
            "#ifdef __FILE__\n#ifdef __DATE__\n#ifdef __TIME__\n__DATE__ __TIME__ __DATE__ __TIME__\n#endif\n#endif\n#endif\n",
        );
        assert_eq!(toks.len(), 4);
        assert_eq!(toks[0].kind, PPKind::StrLit);
        assert_eq!(toks[1].kind, PPKind::StrLit);
        assert_eq!(toks[0].text, toks[2].text);
        assert_eq!(toks[1].text, toks[3].text);

        let date_inner = &toks[0].text[1..toks[0].text.len() - 1];
        assert_eq!(date_inner.len(), 11, "unexpected __DATE__: {date_inner:?}");
        assert!(MONTHS.contains(&&date_inner[0..3]));
        assert_eq!(&date_inner[3..4], " ");
        let day: u32 = date_inner[4..6].trim_start().parse().unwrap();
        assert!((1..=31).contains(&day));
        assert_eq!(&date_inner[6..7], " ");
        let year: u32 = date_inner[7..11].parse().unwrap();
        assert!(year >= 1970);

        let time_inner = &toks[1].text[1..toks[1].text.len() - 1];
        assert_eq!(time_inner.len(), 8, "unexpected __TIME__: {time_inner:?}");
        assert_eq!(&time_inner[2..3], ":");
        assert_eq!(&time_inner[5..6], ":");
        let hour: u32 = time_inner[0..2].parse().unwrap();
        let min: u32 = time_inner[3..5].parse().unwrap();
        let sec: u32 = time_inner[6..8].parse().unwrap();
        assert!(hour < 24 && min < 60 && sec < 60);

        // Verify both promote to valid StrLit tokens.
        let promoted =
            super::super::promote_all(vec![toks[0].clone()], LangMode::default()).unwrap();
        assert!(matches!(&promoted[0].kind, TokenKind::StrLit { value, .. } if value.len() == 11));
        let promoted =
            super::super::promote_all(vec![toks[1].clone()], LangMode::default()).unwrap();
        assert!(matches!(&promoted[0].kind, TokenKind::StrLit { value, .. } if value.len() == 8));

        for bad in [
            "#define __DATE__ \"x\"\n",
            "#undef __DATE__\n",
            "#define __TIME__ \"x\"\n",
            "#undef __TIME__\n",
        ] {
            let err = try_preprocess_str(bad).unwrap_err();
            assert!(
                err.to_string()
                    .contains("predefined macro cannot be defined or undefined"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn line_in_multiline_args_and_spliced_if() {
        let src = "\
#define ADD(a, b) ((a) + (b))
#define L __LINE__
ADD(
    __LINE__,
    L
)
#if 1 && \\
    __LINE__ == 8
ok
#endif
";
        assert_eq!(
            texts(&preprocess_str(src)),
            ["(", "(", "4", ")", "+", "(", "5", ")", ")", "ok"]
        );
    }

    #[test]
    fn if_wb_suffixes() {
        let src = "\
#if 1wb + 2uwb == 3 && -1wb < 0 && -1uwb > 0 && 0x1Fwb == 31 && 0b101uwb == 5
ok
#endif
";
        assert_eq!(texts(&preprocess_str(src)), ["ok"]);
    }

    #[test]
    fn conditional_feature_test_operators() {
        with_temp_dir("has-ops", |dir| {
            let empty = dir.join("empty.bin");
            let data = dir.join("data.bin");
            let hdr = dir.join("local.h");
            let sub = dir.join("subdir");
            let main = dir.join("main.c");
            fs::write(&empty, b"").unwrap();
            fs::write(&data, b"hi").unwrap();
            fs::write(&hdr, "int x;\n").unwrap();
            fs::create_dir(&sub).unwrap();

            let angle_hdr = hdr.display();
            let angle_data = data.display();
            let src = format!(
                "\
#if defined(__has_include) && defined(__has_embed) && defined(__has_c_attribute) \
    && defined(__has_attribute) && defined(__has_builtin)
d1
#endif
#ifdef __has_include
#ifdef __has_embed
#ifdef __has_c_attribute
#ifdef __has_attribute
#ifdef __has_builtin
d2
#endif
#endif
#endif
#endif
#endif
#define Q \"local.h\"
#define A <{angle_hdr}>
#define HAS(x) __has_include(x)
#if __has_include(\"local.h\") && __has_include(<{angle_hdr}>) && __has_include(Q) && __has_include(A) && HAS(\"local.h\")
inc1
#endif
#define local broken
#if __has_include(<{angle_hdr}>) && !__has_include(A)
inc_lit
#endif
#undef local
#if !__has_include(\"missing_xyz.h\") && !__has_include(\"subdir\")
inc0
#endif
#define P limit(0)
#if __has_embed(\"data.bin\") == __STDC_EMBED_FOUND__ && __has_embed(<{angle_data}>) == 1
emb1
#endif
#if __has_embed(\"empty.bin\") == __STDC_EMBED_EMPTY__ && __has_embed(\"data.bin\" P) == 2
emb2
#endif
#if __has_embed(\"missing_xyz.bin\") == __STDC_EMBED_NOT_FOUND__ \
    && __has_embed(\"subdir\") == 0 \
    && __has_embed(\"data.bin\" bogus(1)) == 0 \
    && __has_embed(\"data.bin\" vendor::param(1 + )) == 0
emb0
#endif
#define ATTR nodiscard
#if __has_c_attribute(nodiscard) == 202311L \
    && __has_c_attribute(__nodiscard__) == 202311L \
    && __has_c_attribute(ATTR) == 202311L \
    && __has_c_attribute(deprecated) == 202311L \
    && __has_c_attribute(fallthrough) == 202311L \
    && __has_c_attribute(maybe_unused) == 202311L \
    && __has_c_attribute(noreturn) == 202311L \
    && __has_c_attribute(_Noreturn) == 202311L \
    && __has_c_attribute(___Noreturn__) == 202311L \
    && __has_c_attribute(unsequenced) == 202311L \
    && __has_c_attribute(reproducible) == 202311L \
    && __has_c_attribute(gnu::unused) == 1 \
    && __has_c_attribute(gnu::frobnicate) == 0 \
    && __has_c_attribute(frobnicate) == 0
attr0
#endif
#if __has_attribute(section) && __has_attribute(__section__) \
    && __has_attribute(gnu::section) && __has_attribute(gnu::__section__) \
    && __has_attribute(transparent_union) && __has_attribute(packed) \
    && __has_attribute(mode) && __has_attribute(alias) \
    && __has_attribute(constructor) && __has_attribute(weak) \
    && __has_attribute(nodiscard) == 202311L \
    && __has_attribute(gnu::nodiscard) == 0 \
    && __has_attribute(gnu::maybe_unused) == 0 \
    && __has_attribute(gnu::deprecated) == 1 \
    && __has_attribute(frobnicate) == 0 \
    && __has_attribute(clang::unused) == 0 \
    && __has_attribute(cleanup) == 1 \
    && __has_attribute(gnu_inline) == 1 && __has_attribute(__gnu_inline__) == 1
attr1
#endif
__has_attribute(section) __has_c_attribute(nodiscard)
#define BI __builtin_expect
#if __has_builtin(__builtin_expect) && __has_builtin(BI) \
    && __has_builtin(__builtin_va_arg) && __has_builtin(__builtin_offsetof) \
    && __has_builtin(__builtin_types_compatible_p) \
    && __has_builtin(__builtin_choose_expr) && __has_builtin(__builtin_va_start) \
    && __has_builtin(__builtin_c23_va_start) \
    && __has_builtin(__builtin_bswap64) && __has_builtin(__builtin_add_overflow) \
    && __has_builtin(__builtin_sadd_overflow) \
    && __has_builtin(__builtin_memcpy) && __has_builtin(__builtin_fmax) \
    && __has_builtin(__builtin_creal) && __has_builtin(__atomic_load_n) \
    && !__has_builtin(__builtin_wibble_xyz) && !__has_builtin(expect) \
    && !__has_builtin(__builtin_va_list)
blt1
#endif
"
            );
            fs::write(&main, src).unwrap();
            let sm = SourceManager::new();
            let toks = Preprocessor::new(&sm, LangMode::default())
                .process(&main)
                .unwrap()
                .tokens;
            assert_eq!(
                texts(&toks),
                [
                    "d1", "d2", "inc1", "inc_lit", "inc0", "emb1", "emb2", "emb0", "attr0",
                    "attr1", "1", "202311", "blt1"
                ]
            );
        });
    }

    #[test]
    fn has_include_next_follows_search_chain() {
        with_temp_dir("has-include-next", |dir| {
            let i1 = dir.join("i1");
            let i2 = dir.join("i2");
            fs::create_dir_all(&i1).unwrap();
            fs::create_dir_all(&i2).unwrap();
            fs::write(
                i1.join("p.h"),
                "#if __has_include_next(<p.h>)\nfirst_has_next\n#include_next <p.h>\n#else\nfirst_no_next\n#endif\n",
            )
            .unwrap();
            fs::write(
                i2.join("p.h"),
                "#if __has_include_next(<p.h>)\nsecond_has_next\n#else\nsecond_no_next\n#endif\n",
            )
            .unwrap();
            let main = dir.join("main.c");
            fs::write(
                &main,
                "#include <p.h>\n#if defined(__has_include_next)\nhas_next_defined\n#endif\n",
            )
            .unwrap();
            let sm = SourceManager::new();
            let options = PPOptions { include: vec![i1, i2], ..PPOptions::default() };
            let toks = Preprocessor::new(&sm, LangMode::default())
                .with_options(&options)
                .process(&main)
                .unwrap()
                .tokens;
            assert_eq!(
                texts(&toks),
                ["first_has_next", "second_no_next", "has_next_defined"]
            );
        });
    }

    #[test]
    fn robustness_unusual_files_and_nesting() {
        with_temp_dir("robust", |dir| {
            // Invalid UTF-8 is accepted without panicking: undecodable
            // bytes become marker chars (see `add_source_bytes`), so
            // legacy-encoded source text survives to literal decoding.
            let bad_utf8 = dir.join("bad.c");
            fs::write(&bad_utf8, b"int main(void) { return 0; } \xff\xfe\n").unwrap();
            let sm = SourceManager::new();
            let out = Preprocessor::new(&sm, LangMode::default())
                .process(&bad_utf8)
                .expect("non-UTF-8 source is accepted");
            assert!(out.tokens.iter().any(|t| t.text.contains('\u{1000ff}')));

            // Self-including file hits include depth bound cleanly.
            let self_inc = dir.join("self.c");
            fs::write(&self_inc, "#include \"self.c\"\n").unwrap();
            let err = Preprocessor::new(&sm, LangMode::default())
                .process(&self_inc)
                .unwrap_err();
            assert!(err.to_string().contains("include nesting exceeds"), "{err}");

            // Empty file and 2MB `#embed` file.
            let empty_bin = dir.join("empty.bin");
            let big_bin = dir.join("big.bin");
            fs::write(&empty_bin, b"").unwrap();
            fs::write(&big_bin, vec![b'A'; 2 * 1024 * 1024]).unwrap();
            let emb_empty = dir.join("emb_empty.c");
            fs::write(&emb_empty, "#embed \"empty.bin\" if_empty(42)\n").unwrap();
            let toks = Preprocessor::new(&sm, LangMode::default())
                .process(&emb_empty)
                .unwrap()
                .tokens;
            assert_eq!(texts(&toks), ["42"]);

            let emb_big = dir.join("emb_big.c");
            fs::write(&emb_big, "#embed \"big.bin\"\n").unwrap();
            let toks = Preprocessor::new(&sm, LangMode::default())
                .process(&emb_big)
                .unwrap()
                .tokens;
            assert_eq!(toks.len(), 2 * 2 * 1024 * 1024 - 1);

            // Lone CR directives and no final newline.
            let cr = dir.join("cr.c");
            fs::write(&cr, "#define X 7\rX").unwrap();
            let toks = Preprocessor::new(&sm, LangMode::default())
                .process(&cr)
                .unwrap()
                .tokens;
            assert_eq!(texts(&toks), ["7"]);
        });

        // Deeply nested `__has_embed` limit and repeated directive-blocked calls.
        let nested_emb = format!(
            "#if {}1{}\n#endif\n",
            "__has_embed(\"/dev/null\" limit(".repeat(300),
            "))".repeat(300)
        );
        let err = try_preprocess_str(&nested_emb).unwrap_err();
        assert!(err.to_string().contains("nesting exceeds"), "{err}");

        let blocked = format!(
            "#define F(x) x\n{}1\n#define X 1\n{}\n",
            "F(".repeat(5_000),
            ")".repeat(5_000)
        );
        assert!(!preprocess_str(&blocked).is_empty());
    }

    fn print_str(s: &str, markers: bool) -> String {
        let sm = SourceManager::new();
        let src = sm.add_source(s, PathBuf::from("test.c"));
        Preprocessor::new(&sm, LangMode::default())
            .print_source(src, markers)
            .unwrap()
    }

    #[test]
    fn print_pragma_operator_and_macro_stack() {
        // as gcc -E -P: an unconsumed `_Pragma` prints as a `#pragma` line of
        // its own; `push_macro`/`pop_macro` are executed, not printed
        let src = r#"#define X 1
#define DO(x) _Pragma(#x)
#pragma push_macro("X")
#undef X
a X _Pragma("weird \"s\" \\ t") b DO(pack(1)) c
#pragma pop_macro("X")
X _Pragma("push_macro(\"X\")")
"#;
        assert_eq!(
            print_str(src, false),
            "a X\n#pragma weird \"s\" \\ t\nb\n#pragma pack(1)\nc\n1\n"
        );
        assert_eq!(destringize(r#"L"a\"b\\c\n""#), r#"a"b\c\n"#);
    }

    #[test]
    fn print_spacing_and_avoid_paste() {
        let src = r#"#define P +
#define M -
#define D .
#define E(x) x
#define S /
#define STR(x) #x
int  x=P P 1;
E(+)+E(+) M>D D D E(.)E(.)E(.)
S/ S* a.E(1) x E(1) E(-)- E(<)<= E(%):
STR(a  +  "b\n") L"s\x41" '\'' u8"x" éx x+++++y
"#;
        assert_eq!(
            print_str(src, false),
            r#"int x=+ + 1;
+ + + - >. . . .. .
/ / / * a. 1 x 1 - - < <= % :
"a + \"b\\n\"" L"s\x41" '\'' u8"x" éx x+++++y
"#
        );
    }

    #[test]
    fn print_line_markers_and_directives() {
        with_temp_dir("print", |dir| {
            let header = dir.join("a.h");
            let main = dir.join("main.c");
            fs::write(&header, "int b;\n#pragma once\n").unwrap();
            fs::write(dir.join("d.bin"), "AB").unwrap();
            fs::write(
                &main,
                "int a;\n#include \"a.h\"\nint c;\n#include \"a.h\"\n#line 50 \"virt.c\"\n\
                 int d;\n\n\nint e;\n\n\n\n\n\n\n\n\n\nint f;\n#pragma weak f\n\
                 #embed \"d.bin\" prefix(0,)\n",
            )
            .unwrap();
            let print = |markers| {
                let sm = SourceManager::new();
                Preprocessor::new(&sm, LangMode::default())
                    .print(&main, markers)
                    .unwrap()
            };
            let quoted = |path: &Path| quote_file_name(&fs::canonicalize(path).unwrap());
            let (m, h) = (quoted(&main), quoted(&header));
            assert_eq!(
                print(true),
                format!(
                    "# 1 {m}\nint a;\n# 1 {h} 1\nint b;\n# 3 {m} 2\nint c;\n\
                     # 50 \"virt.c\"\nint d;\n\n\nint e;\n# 63 \"virt.c\"\nint f;\n\
                     #pragma weak f\n0,65,66\n"
                )
            );
            assert_eq!(
                print(false),
                "int a;\nint b;\nint c;\nint d;\nint e;\nint f;\n#pragma weak f\n0,65,66\n"
            );
        });
    }

    #[test]
    fn include_guard_optimisation_skips_and_reincludes() {
        with_temp_dir("mi-guard", |dir| {
            // Standard `#ifndef` guard with leading/trailing comments and a
            // nested `#if ... #else ... #endif` (must still qualify).
            let guarded = dir.join("guarded.h");
            fs::write(
                &guarded,
                "/* leading comment */\n\n\
                 #ifndef GUARD_H\n\
                 #define GUARD_H\n\
                 #if 0\n\
                 int dead;\n\
                 #else\n\
                 int a;\n\
                 #endif\n\
                 #endif /* GUARD_H */\n\
                 // trailing comment\n",
            )
            .unwrap();

            // `#if !defined(X)` and `#if !defined X` forms.
            let notdef_paren = dir.join("notdef_paren.h");
            fs::write(
                &notdef_paren,
                "#if !defined(ND_PAREN)\n#define ND_PAREN\nint b;\n#endif\n",
            )
            .unwrap();
            let notdef_bare = dir.join("notdef_bare.h");
            fs::write(
                &notdef_bare,
                "#if !defined ND_BARE\n#define ND_BARE\nint c;\n#endif\n",
            )
            .unwrap();

            // Guard without internal `#define`: still recognized and skipped
            // only while the macro is defined.
            let ext_guard = dir.join("ext_guard.h");
            fs::write(&ext_guard, "#ifndef EXT_G\nint e;\n#endif\n").unwrap();

            let main = dir.join("main.c");
            fs::write(
                &main,
                "#include \"guarded.h\"\n\
                 #include \"guarded.h\"\n\
                 #undef GUARD_H\n\
                 #include \"guarded.h\"\n\
                 #include \"guarded.h\"\n\
                 #include \"notdef_paren.h\"\n\
                 #include \"notdef_paren.h\"\n\
                 #include \"notdef_bare.h\"\n\
                 #include \"notdef_bare.h\"\n\
                 #include \"ext_guard.h\"\n\
                 #include \"ext_guard.h\"\n\
                 #define EXT_G\n\
                 #include \"ext_guard.h\"\n\
                 #undef EXT_G\n\
                 #include \"ext_guard.h\"\n",
            )
            .unwrap();

            let sm = SourceManager::new();
            let mut pp = Preprocessor::new(&sm, LangMode::default());
            let src = pp.load_root(&main).unwrap();
            let mut out = Vec::new();
            pp.run_file(src, 0, &mut out).unwrap();

            assert_eq!(
                texts(&out),
                [
                    "int", "a", ";", "int", "a", ";", "int", "b", ";", "int", "c", ";", "int", "e",
                    ";", "int", "e", ";", "int", "e", ";",
                ]
            );

            let id_of = |p: &Path| pp.loaded[&fs::canonicalize(p).unwrap()];
            assert_eq!(
                pp.include_guards.get(&id_of(&guarded)).map(String::as_str),
                Some("GUARD_H")
            );
            assert_eq!(
                pp.include_guards
                    .get(&id_of(&notdef_paren))
                    .map(String::as_str),
                Some("ND_PAREN")
            );
            assert_eq!(
                pp.include_guards
                    .get(&id_of(&notdef_bare))
                    .map(String::as_str),
                Some("ND_BARE")
            );
            assert_eq!(
                pp.include_guards
                    .get(&id_of(&ext_guard))
                    .map(String::as_str),
                Some("EXT_G")
            );
        });
    }

    #[test]
    fn include_guard_disqualified_cases_and_unguarded_reuse() {
        with_temp_dir("mi-disqual", |dir| {
            // Tokens after the final `#endif` must disqualify the guard.
            let after_toks = dir.join("after_toks.h");
            fs::write(
                &after_toks,
                "#ifndef AFTER_H\n#define AFTER_H\nint once_a;\n#endif\nint always_a;\n",
            )
            .unwrap();

            // Directive after the final `#endif` must disqualify the guard.
            let after_dir = dir.join("after_dir.h");
            fs::write(
                &after_dir,
                "#ifndef AFTER_D\n#define AFTER_D\nint once_d;\n#endif\n#define SEEN_D 1\n",
            )
            .unwrap();

            // `#else` on the outer conditional must disqualify the guard.
            let outer_else = dir.join("outer_else.h");
            fs::write(
                &outer_else,
                "#ifndef ELSE_H\n#define ELSE_H\nint first_e;\n#else\nint second_e;\n#endif\n",
            )
            .unwrap();

            // `#elif` on the outer conditional must disqualify the guard.
            let outer_elif = dir.join("outer_elif.h");
            fs::write(
                &outer_elif,
                "#ifndef ELIF_H\n#define ELIF_H\nint first_el;\n#elif 1\nint second_el;\n#endif\n",
            )
            .unwrap();

            // Tokens before `#ifndef` must disqualify the guard.
            let before_toks = dir.join("before_toks.h");
            fs::write(
                &before_toks,
                "int pre;\n#ifndef BEFORE_H\n#define BEFORE_H\nint body;\n#endif\n",
            )
            .unwrap();

            // Completely unguarded header included twice (reuses token cache).
            let unguarded = dir.join("unguarded.h");
            fs::write(&unguarded, "int dup;\n").unwrap();

            let main = dir.join("main.c");
            fs::write(
                &main,
                "#include \"after_toks.h\"\n\
                 #include \"after_toks.h\"\n\
                 #include \"after_dir.h\"\n\
                 #undef SEEN_D\n\
                 #include \"after_dir.h\"\n\
                 SEEN_D\n\
                 #include \"outer_else.h\"\n\
                 #include \"outer_else.h\"\n\
                 #include \"outer_elif.h\"\n\
                 #include \"outer_elif.h\"\n\
                 #include \"before_toks.h\"\n\
                 #include \"before_toks.h\"\n\
                 #include \"unguarded.h\"\n\
                 #include \"unguarded.h\"\n",
            )
            .unwrap();

            let sm = SourceManager::new();
            let mut pp = Preprocessor::new(&sm, LangMode::default());
            let src = pp.load_root(&main).unwrap();
            let mut out = Vec::new();
            pp.run_file(src, 0, &mut out).unwrap();

            assert_eq!(
                texts(&out),
                [
                    "int",
                    "once_a",
                    ";",
                    "int",
                    "always_a",
                    ";",
                    "int",
                    "always_a",
                    ";",
                    "int",
                    "once_d",
                    ";",
                    "1",
                    "int",
                    "first_e",
                    ";",
                    "int",
                    "second_e",
                    ";",
                    "int",
                    "first_el",
                    ";",
                    "int",
                    "second_el",
                    ";",
                    "int",
                    "pre",
                    ";",
                    "int",
                    "body",
                    ";",
                    "int",
                    "pre",
                    ";",
                    "int",
                    "dup",
                    ";",
                    "int",
                    "dup",
                    ";",
                ]
            );

            for p in [
                &after_toks,
                &after_dir,
                &outer_else,
                &outer_elif,
                &before_toks,
                &unguarded,
            ] {
                let id = pp.loaded[&fs::canonicalize(p).unwrap()];
                assert!(
                    !pp.include_guards.contains_key(&id),
                    "{} should not have an include guard",
                    p.display()
                );
                assert!(
                    pp.tokenized.contains_key(&id),
                    "{} should be cached in tokenized map",
                    p.display()
                );
            }
        });
    }

    #[test]
    fn file_and_line_unchanged_with_cached_and_guarded_headers() {
        with_temp_dir("mi-file-line", |dir| {
            let guarded = dir.join("g.h");
            fs::write(
                &guarded,
                "#ifndef G_H\n#define G_H\n__LINE__ __FILE__\n#endif\n",
            )
            .unwrap();

            let unguarded = dir.join("u.h");
            fs::write(&unguarded, "__LINE__ __FILE__\n").unwrap();

            let main = dir.join("main.c");
            fs::write(
                &main,
                "__LINE__ __FILE__\n\
                 #include \"g.h\"\n\
                 __LINE__ __FILE__\n\
                 #include \"g.h\"\n\
                 __LINE__ __FILE__\n\
                 #include \"u.h\"\n\
                 #include \"u.h\"\n\
                 __LINE__ __FILE__\n",
            )
            .unwrap();

            let sm = SourceManager::new();
            let toks = Preprocessor::new(&sm, LangMode::default())
                .process(&main)
                .unwrap()
                .tokens;
            let m_lit = quote_file_name(&main);
            let g_lit = quote_file_name(&fs::canonicalize(&guarded).unwrap());
            let u_lit = quote_file_name(&fs::canonicalize(&unguarded).unwrap());
            assert_eq!(
                texts(&toks),
                [
                    "1",
                    m_lit.as_str(),
                    "3",
                    g_lit.as_str(),
                    "3",
                    m_lit.as_str(),
                    "5",
                    m_lit.as_str(),
                    "1",
                    u_lit.as_str(),
                    "1",
                    u_lit.as_str(),
                    "8",
                    m_lit.as_str(),
                ]
            );
        });
    }
}
