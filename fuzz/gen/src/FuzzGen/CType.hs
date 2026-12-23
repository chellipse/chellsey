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
  , structLayout
  , fieldOffsetOf
  , fieldLayoutOf
  , fieldTypeOf
  , bfPromotedKind
  , fieldValueKind
  , spellStructType
  , structTag
  , structDefOf
  , structDepth
  , isStructUnion
  , isPointer
  , kindSpellings
  , canonicalSpelling
  , specifiersKind
  , kindAbbrev
  )
where

import Data.Bits (xor)
import Data.List (intercalate, sort)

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

-- | Object types: integers, pointers, arrays, and (anonymous, structural)
-- structs and unions with named fields.
data CType
  = TInt IntKind
  | TPtr CType
  | TArray CType Integer
  | TStruct [(String, CType)]
  | TUnion [(String, CType)]
  | TBitField CType Integer
  | TFunPtr CType [CType]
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
  TFunPtr _ _ -> targetPtrBytes t
  TArray e n -> n * sizeOf t e
  ty@(TStruct _) -> layoutSize t ty
  ty@(TUnion _) -> layoutSize t ty
  TBitField e _ -> sizeOf t e

-- | @alignof@: scalars are self-aligned; an array aligns as its element;
-- a struct/union aligns to its most-aligned member.
alignOf :: Target -> CType -> Integer
alignOf t = \case
  TArray e _ -> alignOf t e
  TStruct fs -> maximum (0 : map (alignOf t . snd) fs)
  TUnion fs -> maximum (0 : map (alignOf t . snd) fs)
  TBitField e _ -> alignOf t e
  ty -> sizeOf t ty

layoutSize :: Target -> CType -> Integer
layoutSize t ty = let (sz, _, _) = structLayout t ty in sz

-- | SysV x86-64 layout of a struct/union. Returns (size, alignment,
-- [(name, byteOffset, bitOffset, widthIfBitField, declaredType)]).
--
-- Bit-field allocation (measured from gcc): fields are placed in order at
-- the current bit position if they fit in the remaining bits of the
-- current type-sized, type-aligned unit, else at the next such unit;
-- ordinary members align to their alignment. A zero-width bit-field
-- aligns the position to its type's unit boundary. Promotion of a
-- bit-field value (see 'bfPromotedKind') and sign-extension on read
-- follow gcc's documented/observed choices; see README.
structLayout :: Target -> CType -> (Integer, Integer, [(String, Integer, Integer, Maybe Integer, CType)])
structLayout t = \case
  TStruct fs ->
    let al = maximum (0 : map (alignOf t . snd) fs)
        step (posB, acc) (name, fty) = case fty of
          TBitField (TInt k) w ->
            let unitBits = sizeOf t (TInt k) * 8
                unitStart = (posB `div` unitBits) * unitBits
                start
                  | w == 0 = alignUp unitBits posB
                  | unitBits - (posB - unitStart) >= w = posB
                  | otherwise = unitStart + unitBits
             in (start + w, acc ++ [(name, start `div` 8, start `mod` 8, Just w, TBitField (TInt k) w)])
          _ ->
            let o = alignUp (alignOf t fty * 8) posB
             in (o + sizeOf t fty * 8, acc ++ [(name, o `div` 8, 0, Nothing, fty)])
        (endB, offsets) = foldl step (0, []) fs
     in (alignUp (max 1 al * 8) endB `div` 8, al, offsets)
  TUnion fs ->
    let al = maximum (0 : map (alignOf t . snd) fs)
        sz = maximum (0 : map (sizeOf t . snd) fs)
     in (alignUp (max 1 al) sz, al, [(n, 0, 0, widthOf fty, fty) | (n, fty) <- fs])
  _ -> (0, 1, [])
  where
    alignUp a x = if a <= 1 then x else ((x + a - 1) `div` a) * a
    widthOf = \case
      TBitField _ w -> Just w
      _ -> Nothing

-- | Byte offset of a field within a struct/union type (for a bit-field,
-- the byte containing its first bit).
fieldOffsetOf :: Target -> CType -> String -> Maybe Integer
fieldOffsetOf t ty name = case fieldLayoutOf t ty name of
  Just (o, _, _, _) -> Just o
  Nothing -> Nothing

-- | Layout of one field: (byteOffset, bitOffset, widthIfBitField, declaredType).
fieldLayoutOf :: Target -> CType -> String -> Maybe (Integer, Integer, Maybe Integer, CType)
fieldLayoutOf t ty name = lookup name [(n, (o, b, w, fty)) | (n, o, b, w, fty) <- layoutOffsets]
  where
    (_, _, layoutOffsets) = structLayout t ty

-- | The integer kind a bit-field value promotes to in expressions (gcc's
-- choice, probed by _Generic on promoted contexts): to int whenever int
-- can represent all values of the bit-field (width-based: signed width
-- <=31 or unsigned width <=31 on x86-64), otherwise the declared kind.
-- (Unsigned long/long long bit-fields are not generated: gcc's load
-- sign-extension for them in operations is a quirk we do not model.)
bfPromotedKind :: Target -> IntKind -> Integer -> IntKind
bfPromotedKind t k w
  | fitsInInt = KInt
  | otherwise = k
  where
    (lo, hi)
      | k == KBool = (0, 1)
      | isSigned t k = (-(2 ^ (w - 1)), 2 ^ (w - 1) - 1)
      | otherwise = (0, 2 ^ w - 1)
    fitsInInt = kindMin t KInt <= lo && hi <= kindMax t KInt

-- | The kind of a field's value when read (declared kind for ordinary
-- fields, promoted kind for bit-fields); Nothing for non-scalar fields.
fieldValueKind :: Target -> CType -> Maybe IntKind
fieldValueKind t = \case
  TInt k -> Just k
  TBitField (TInt k) w -> Just (bfPromotedKind t k w)
  _ -> Nothing

fieldTypeOf :: CType -> String -> Maybe CType
fieldTypeOf (TStruct fs) n = lookup n fs
fieldTypeOf (TUnion fs) n = lookup n fs
fieldTypeOf _ _ = Nothing

isStructUnion :: CType -> Bool
isStructUnion (TStruct _) = True
isStructUnion (TUnion _) = True
isStructUnion _ = False

-- | Struct/union types are named by a tag derived from their structure
-- (FNV-1a over a canonical structural rendering), so structurally equal
-- types share a tag and are the same C type, while distinct types get
-- distinct tags (up to hash collision). Definitions are emitted once per
-- program by the renderer; references spell as @struct S<hash>@.
structTag :: CType -> String
structTag ty = "S" ++ show hex
  where
    hex = foldl step (2166136261 :: Integer) (structural ty)
    step h c = ((h `xor` fromIntegral (fromEnum c)) * 16777619) `mod` 4294967296
    structural = \case
      TInt k -> "i:" ++ show k ++ ";"
      TBitField e w -> "b" ++ show w ++ ":" ++ structural e
      TFunPtr r ps -> "f:" ++ structural r ++ "(" ++ intercalate "," (map structural ps) ++ ")"
      TPtr e -> "p:" ++ structural e
      TArray e n -> "a" ++ show n ++ ":" ++ structural e
      TStruct fs -> "s{" ++ concatMap (\(fn, fty) -> fn ++ ":" ++ structural fty ++ ",") fs ++ "}"
      TUnion fs -> "u{" ++ concatMap (\(fn, fty) -> fn ++ ":" ++ structural fty ++ ",") fs ++ "}"

-- | Nesting depth of struct/union types (definition emission order).
structDepth :: CType -> Int
structDepth = \case
  TStruct fs -> 1 + maximum (0 : map (structDepth . snd) fs)
  TUnion fs -> 1 + maximum (0 : map (structDepth . snd) fs)
  TPtr e -> structDepth e
  TArray e _ -> structDepth e
  TBitField e _ -> structDepth e
  TFunPtr r ps -> maximum (0 : structDepth r : map structDepth ps)
  TInt _ -> 0

-- | The reference spelling of a struct/union type, e.g. @struct S123@.
spellStructType :: CType -> String
spellStructType ty = case ty of
  TStruct _ -> "struct " ++ structTag ty
  TUnion _ -> "union " ++ structTag ty
  _ -> spellBaseKind ty
  where
    spellBaseKind = \case
      TInt k -> unwords (canonicalSpelling k)
      TPtr e -> spellBaseKind e
      TFunPtr e _ -> spellBaseKind e
      TArray e _ -> spellBaseKind e
      sty@(TStruct _) -> spellStructType sty
      sty@(TUnion _) -> spellStructType sty

-- | The full definition of a struct/union type, e.g.
-- @struct S123 { int a; char b; };@
structDefOf :: CType -> String
structDefOf ty = spellStructType ty ++ " { " ++ fieldsOf ty ++ " };"
  where
    fieldsOf = \case
      TStruct fs -> intercalate "; " [spellField (n, fty) | (n, fty) <- fs] ++ ";"
      TUnion fs -> intercalate "; " [spellField (n, fty) | (n, fty) <- fs] ++ ";"
      _ -> ""
    spellField (n, fty) = case fty of
      TBitField (TInt k) w -> unwords (canonicalSpelling k) ++ " " ++ n ++ " : " ++ show w
      _ -> spellBaseKind fty ++ " " ++ spellDeclarator fty n
    spellBaseKind = \case
      TInt k -> unwords (canonicalSpelling k)
      TPtr e -> spellBaseKind e
      TFunPtr e _ -> spellBaseKind e
      TArray e _ -> spellBaseKind e
      TBitField e _ -> spellBaseKind e
      sty@(TStruct _) -> spellStructType sty
      sty@(TUnion _) -> spellStructType sty
    spellDeclarator ty' inner = case ty' of
      TInt _ -> inner
      TPtr e -> spellDeclarator e ('*' : inner)
      TFunPtr ret ps -> spellDeclarator ret ("(*" ++ inner ++ ")(" ++ spellParams ps ++ ")")
      TArray e n -> spellDeclarator e (wrap inner ++ "[" ++ show n ++ "]")
      _ -> inner
      where
        spellParams [] = "void"
        spellParams ps = intercalate ", " (map spellParamTy ps)
        spellParamTy = \case
          TInt k -> unwords (canonicalSpelling k)
          TPtr e -> spellParamTy e ++ " *"
          TFunPtr r ps -> spellBaseKind r ++ " (* )(" ++ spellParams ps ++ ")"
          TArray e _ -> spellParamTy e ++ "[]"
          TBitField e _ -> spellParamTy e
          sty@(TStruct _) -> spellStructType sty
          sty@(TUnion _) -> spellStructType sty
        wrap s@('*' : _) = "(" ++ s ++ ")"
        wrap s = s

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
  TBitField (TInt k) _ -> Just k
  TPtr e -> baseKindOfC e
  TArray e _ -> baseKindOfC e
  _ -> Nothing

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
