-- | The generator's model of C types: the integer kinds, a target's widths,
-- integer rank, the integer promotions, the usual arithmetic conversions and
-- integer conversions. Written from the C standard (C17/C23 6.2.5, 6.2.6.2,
-- 6.3.1.1-6.3.1.3, 6.3.1.8) and gcc's documented implementation-defined
-- choices for x86-64; never from chellsey's sources (see README.md).
module FuzzGen.CType
  ( IntKind (..)
  , allKinds
  , CType (..)
  , Target (..)
  , x86_64
  , tiny8
  , isSigned
  , intBits
  , kindMin
  , kindMax
  , inRange
  , rank
  , promote
  , usualArith
  , unsignedOf
  , convertTo
  , sizeOf
  , alignOf
  , decay
  , intKindOf
  , arrayDims
  , arrayTotal
  , baseKindOfC
  , isPointer
  , kindSpellings
  , canonicalSpelling
  , specifiersKind
  , kindAbbrev
  )
where

import Data.List (sort)

-- | The standard integer types. Plain @char@ is its own kind: it is a type
-- distinct from both @signed char@ and @unsigned char@ (6.2.5p15).
data IntKind
  = KBool
  | KChar
  | KSChar
  | KUChar
  | KShort
  | KUShort
  | KInt
  | KUInt
  | KLong
  | KULong
  | KLLong
  | KULLong
  deriving (Eq, Ord, Show, Enum, Bounded)

allKinds :: [IntKind]
allKinds = [minBound .. maxBound]

-- | Object types. M0 evaluates only integers; pointers and arrays exist for
-- @sizeof@ and for the type probes.
data CType
  = TInt IntKind
  | TPtr CType
  | TArray CType Integer
  deriving (Eq, Ord, Show)

-- | The implementation-defined parameters of the integer model.
-- 'x86_64' is the real target; 'tiny8' is an artificial 8-bit-int target
-- that lets the unit tests verify the UB repair forms exhaustively.
data Target = Target
  { targetName :: String
  , targetBits :: IntKind -> Int
  , targetCharSigned :: Bool
  , targetPtrBytes :: Integer
  }

-- | x86-64 SysV (LP64), as gcc implements it: plain char is signed.
x86_64 :: Target
x86_64 =
  Target
    { targetName = "x86_64"
    , targetBits = \case
        KBool -> 1
        KChar -> 8
        KSChar -> 8
        KUChar -> 8
        KShort -> 16
        KUShort -> 16
        KInt -> 32
        KUInt -> 32
        KLong -> 64
        KULong -> 64
        KLLong -> 64
        KULLong -> 64
    , targetCharSigned = True
    , targetPtrBytes = 8
    }

-- | A model-only target where int is 8 bits wide (short = int, long = long
-- long = 16 bits), so every pair of int operands can be enumerated.
tiny8 :: Target
tiny8 =
  Target
    { targetName = "tiny8"
    , targetBits = \case
        KBool -> 1
        KLong -> 16
        KULong -> 16
        KLLong -> 16
        KULLong -> 16
        _ -> 8
    , targetCharSigned = True
    , targetPtrBytes = 2
    }

isSigned :: Target -> IntKind -> Bool
isSigned t = \case
  KChar -> targetCharSigned t
  k -> k `elem` [KSChar, KShort, KInt, KLong, KLLong]

-- | Width in bits (value bits plus the sign bit, if any).
intBits :: Target -> IntKind -> Int
intBits = targetBits

kindMin :: Target -> IntKind -> Integer
kindMin t k
  | isSigned t k = negate (2 ^ (intBits t k - 1))
  | otherwise = 0

kindMax :: Target -> IntKind -> Integer
kindMax t k
  | isSigned t k = 2 ^ (intBits t k - 1) - 1
  | otherwise = 2 ^ intBits t k - 1

inRange :: Target -> IntKind -> Integer -> Bool
inRange t k v = kindMin t k <= v && v <= kindMax t k

-- | Integer conversion rank (6.3.1.1p1); only the order matters.
rank :: IntKind -> Int
rank = \case
  KBool -> 0
  KChar -> 1
  KSChar -> 1
  KUChar -> 1
  KShort -> 2
  KUShort -> 2
  KInt -> 3
  KUInt -> 3
  KLong -> 4
  KULong -> 4
  KLLong -> 5
  KULLong -> 5

-- | The integer promotions (6.3.1.1p2): a type of rank below int becomes int
-- if int can represent all its values, else unsigned int.
promote :: Target -> IntKind -> IntKind
promote t k
  | rank k < rank KInt =
      if kindMin t KInt <= kindMin t k && kindMax t k <= kindMax t KInt
        then KInt
        else KUInt
  | otherwise = k

-- | The usual arithmetic conversions for two integer operands (6.3.1.8p1).
usualArith :: Target -> IntKind -> IntKind -> IntKind
usualArith t a0 b0
  | a == b = a
  | isSigned t a == isSigned t b = if rank a >= rank b then a else b
  | rank u >= rank s = u
  | kindMin t s <= kindMin t u && kindMax t u <= kindMax t s = s
  | otherwise = unsignedOf s
  where
    a = promote t a0
    b = promote t b0
    (u, s) = if isSigned t a then (b, a) else (a, b)

-- | The unsigned type corresponding to a (signed) kind.
unsignedOf :: IntKind -> IntKind
unsignedOf = \case
  KChar -> KUChar
  KSChar -> KUChar
  KShort -> KUShort
  KInt -> KUInt
  KLong -> KULong
  KLLong -> KULLong
  k -> k

-- | Convert a mathematical value to an integer kind. To @_Bool@: nonzero is 1
-- (6.3.1.2). To unsigned: add or subtract 2^N until in range (6.3.1.3p2).
-- To signed, out of range: implementation-defined (6.3.1.3p3); gcc reduces
-- modulo 2^N, i.e. the same add-or-subtract rule.
convertTo :: Target -> IntKind -> Integer -> Integer
convertTo t k v
  | k == KBool = if v /= 0 then 1 else 0
  | inRange t k v = v
  | isSigned t k = if m > kindMax t k then m - modulus else m
  | otherwise = m
  where
    modulus = 2 ^ intBits t k
    m = v `mod` modulus

-- | @sizeof@ in bytes. Integer kinds are their width rounded up to bytes.
sizeOf :: Target -> CType -> Integer
sizeOf t = \case
  TInt k -> max 1 (toInteger (intBits t k) `div` 8)
  TPtr _ -> targetPtrBytes t
  TArray e n -> n * sizeOf t e

-- | @alignof@: scalars are self-aligned; an array aligns as its element.
alignOf :: Target -> CType -> Integer
alignOf t = \case
  TArray e _ -> alignOf t e
  ty -> sizeOf t ty

-- | Array-to-pointer conversion (6.3.2.1p3), applied to every operand
-- except that of @sizeof@.
decay :: CType -> CType
decay = \case
  TArray e _ -> TPtr e
  ty -> ty

intKindOf :: CType -> Maybe IntKind
intKindOf = \case
  TInt k -> Just k
  _ -> Nothing

-- | The lengths of nested array layers, outermost first ([] if not an array).
arrayDims :: CType -> [Integer]
arrayDims = \case
  TArray e n -> n : arrayDims e
  _ -> []

-- | Total number of elements in an (possibly nested) array type.
arrayTotal :: CType -> Integer
arrayTotal = product . arrayDims

-- | The integer kind at the bottom of nested pointers/arrays.
baseKindOfC :: CType -> Maybe IntKind
baseKindOfC = \case
  TInt k -> Just k
  TPtr e -> baseKindOfC e
  TArray e _ -> baseKindOfC e

isPointer :: CType -> Bool
isPointer = \case
  TPtr _ -> True
  _ -> False

-- | Every specifier multiset that names a kind (6.7.2p2; @bool@ is C23).
-- Any order of the words is valid; the generator permutes them.
kindSpellings :: IntKind -> [[String]]
kindSpellings = \case
  KBool -> [["_Bool"], ["bool"]]
  KChar -> [["char"]]
  KSChar -> [["signed", "char"]]
  KUChar -> [["unsigned", "char"]]
  KShort -> [["short"], ["signed", "short"], ["short", "int"], ["signed", "short", "int"]]
  KUShort -> [["unsigned", "short"], ["unsigned", "short", "int"]]
  KInt -> [["int"], ["signed"], ["signed", "int"]]
  KUInt -> [["unsigned"], ["unsigned", "int"]]
  KLong -> [["long"], ["signed", "long"], ["long", "int"], ["signed", "long", "int"]]
  KULong -> [["unsigned", "long"], ["unsigned", "long", "int"]]
  KLLong ->
    [ ["long", "long"]
    , ["signed", "long", "long"]
    , ["long", "long", "int"]
    , ["signed", "long", "long", "int"]
    ]
  KULLong -> [["unsigned", "long", "long"], ["unsigned", "long", "long", "int"]]

canonicalSpelling :: IntKind -> [String]
canonicalSpelling = \case
  KUInt -> ["unsigned", "int"]
  k -> case kindSpellings k of
    s : _ -> s
    [] -> error "canonicalSpelling: kind without spellings"

-- | Which kind a list of type specifiers denotes, in any order.
specifiersKind :: [String] -> Maybe IntKind
specifiersKind ws =
  case [k | k <- allKinds, sort ws `elem` map sort (kindSpellings k)] of
    [k] -> Just k
    _ -> Nothing

-- | Short tags used for variable names.
kindAbbrev :: IntKind -> String
kindAbbrev = \case
  KBool -> "b"
  KChar -> "c"
  KSChar -> "sc"
  KUChar -> "uc"
  KShort -> "s"
  KUShort -> "us"
  KInt -> "i"
  KUInt -> "ui"
  KLong -> "l"
  KULong -> "ul"
  KLLong -> "ll"
  KULLong -> "ull"
