-- | Integer constants (C23 6.4.4.1): reading a constant's spelling back into
-- its value and type, and spelling a value. The type checker and the
-- interpreter only ever see a constant's text, so they re-derive what the
-- generator meant instead of trusting it.
module FuzzGen.Literal
  ( Radix (..)
  , Suffix (..)
  , LongSuffix (..)
  , parseIntLiteral
  , candidateKinds
  , literalKind
  , literalTypeOf
  , isLiteralKind
  , spellLiteral
  , LiteralStyle (..)
  , plainStyle
  )
where

import Data.Char (digitToInt, isDigit, isHexDigit, toUpper)
import Data.List (find)
import FuzzGen.CType
import Numeric (showBin, showHex, showOct)

data Radix = Decimal | Octal | Hex | Bin
  deriving (Eq, Show, Enum, Bounded)

data LongSuffix = NoLong | Long | LongLong
  deriving (Eq, Show, Enum, Bounded)

data Suffix = Suffix {sufUnsigned :: Bool, sufLong :: LongSuffix}
  deriving (Eq, Show)

-- | Parse an integer constant: prefix, digits with optional C23 digit
-- separators, suffix. Nothing for anything that is not a valid constant.
parseIntLiteral :: String -> Maybe (Integer, Radix, Suffix)
parseIntLiteral s = do
  let (body, sufText) = splitSuffix s
  suf <- parseSuffix sufText
  (radix, digits) <- case body of
    '0' : x : rest | x `elem` "xX" -> Just (Hex, rest)
    '0' : b : rest | b `elem` "bB" -> Just (Bin, rest)
    "0" -> Just (Octal, "0")
    '0' : rest -> Just (Octal, '0' : rest)
    d : _ | isDigit d -> Just (Decimal, body)
    _ -> Nothing
  ds <- separatedDigits (digitOk radix) digits
  pure (foldl (\acc d -> acc * base radix + toInteger (digitToInt d)) 0 ds, radix, suf)
  where
    splitSuffix str =
      let r = reverse str
          (sufR, bodyR) = span (`elem` "uUlL") r
       in (reverse bodyR, reverse sufR)

base :: Radix -> Integer
base = \case
  Decimal -> 10
  Octal -> 8
  Hex -> 16
  Bin -> 2

digitOk :: Radix -> Char -> Bool
digitOk = \case
  Decimal -> isDigit
  Octal -> (`elem` "01234567")
  Hex -> isHexDigit
  Bin -> (`elem` "01")

-- | Digits with single separators strictly between digits (6.4.4.1p1).
separatedDigits :: (Char -> Bool) -> String -> Maybe String
separatedDigits ok = \case
  d : rest | ok d -> (d :) <$> go rest
  _ -> Nothing
  where
    go = \case
      [] -> Just []
      '\'' : d : rest | ok d -> (d :) <$> go rest
      d : rest | ok d -> (d :) <$> go rest
      _ -> Nothing

parseSuffix :: String -> Maybe Suffix
parseSuffix str = case str of
  "" -> Just (Suffix False NoLong)
  [u] | isU u -> Just (Suffix True NoLong)
  _ -> case break isU str of
    (ls, "") -> Suffix False <$> longPart ls
    ("", _ : ls) -> Suffix True <$> nonEmptyLong ls
    (ls, [_]) -> Suffix True <$> nonEmptyLong ls
    _ -> Nothing
  where
    isU c = c == 'u' || c == 'U'
    nonEmptyLong ls = if null ls then Nothing else longPart ls
    longPart = \case
      "" -> Just NoLong
      "l" -> Just Long
      "L" -> Just Long
      "ll" -> Just LongLong
      "LL" -> Just LongLong
      _ -> Nothing

-- | The candidate list of 6.4.4.1p6, in order: the constant's type is the
-- first that can represent its value.
candidateKinds :: Radix -> Suffix -> [IntKind]
candidateKinds radix (Suffix u l) = case (u, l, radix == Decimal) of
  (False, NoLong, True) -> [KInt, KLong, KLLong]
  (False, NoLong, False) -> [KInt, KUInt, KLong, KULong, KLLong, KULLong]
  (True, NoLong, _) -> [KUInt, KULong, KULLong]
  (False, Long, True) -> [KLong, KLLong]
  (False, Long, False) -> [KLong, KULong, KLLong, KULLong]
  (True, Long, _) -> [KULong, KULLong]
  (False, LongLong, True) -> [KLLong]
  (False, LongLong, False) -> [KLLong, KULLong]
  (True, LongLong, _) -> [KULLong]

-- | The type of a constant with this radix, suffix and value, if it has a
-- standard type. (gcc gives the rest an extended or unsigned type with a
-- warning; the generator never spells such constants.)
literalKind :: Target -> Radix -> Suffix -> Integer -> Maybe IntKind
literalKind t radix suf v = find (\k -> inRange t k v) (candidateKinds radix suf)

-- | Value and type of a constant's spelling.
literalTypeOf :: Target -> String -> Maybe (Integer, IntKind)
literalTypeOf t s = do
  (v, radix, suf) <- parseIntLiteral s
  k <- literalKind t radix suf v
  pure (v, k)

-- | Kinds that an unprefixed integer constant can have.
isLiteralKind :: IntKind -> Bool
isLiteralKind k = k `elem` [KInt, KUInt, KLong, KULong, KLLong, KULLong]

-- | How to spell a constant beyond its radix and suffix.
data LiteralStyle = LiteralStyle
  { styleUpperPrefix :: Bool
  , styleUpperDigits :: Bool
  , styleUpperSuffix :: Bool
  , styleUnsignedFirst :: Bool
  , styleSeparators :: [Int]
  }

plainStyle :: LiteralStyle
plainStyle = LiteralStyle False False False True []

-- | Spell a nonnegative value. 'styleSeparators' lists digit positions
-- (counted from the first digit) that get a @'@ before them; positions
-- outside the digit string are ignored.
spellLiteral :: LiteralStyle -> Radix -> Suffix -> Integer -> String
spellLiteral st radix (Suffix u l) v
  | v < 0 = error "spellLiteral: negative value"
  | otherwise = prefix ++ separate digits ++ suffix
  where
    up b = if b then map toUpper else id
    (prefix, digits) = case radix of
      Decimal -> ("", show v)
      Octal -> ("0", if v == 0 then "" else showOct v "")
      Hex -> (up (styleUpperPrefix st) "0x", up (styleUpperDigits st) (showHex v ""))
      Bin -> (up (styleUpperPrefix st) "0b", showBin v "")
    separate ds =
      concat [if i `elem` styleSeparators st && i > 0 then ['\'', d] else [d] | (i, d) <- zip [0 :: Int ..] ds]
    uPart = if u then up (styleUpperSuffix st) "u" else ""
    lPart = up (styleUpperSuffix st) $ case l of
      NoLong -> ""
      Long -> "l"
      LongLong -> "ll"
    suffix = if styleUnsignedFirst st then uPart ++ lPart else lPart ++ uPart
