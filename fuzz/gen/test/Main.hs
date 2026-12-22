module Main (main) where

import Control.Monad (unless)
import Data.IORef
import Data.Map.Strict qualified as Map
import Data.Maybe (isNothing)
import FuzzGen.Build
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Gen
import FuzzGen.Interp
import FuzzGen.Literal
import FuzzGen.Program
import FuzzGen.Repair
import FuzzGen.TypeCheck
import System.Exit (exitFailure)
import Test.QuickCheck

main :: IO ()
main = do
  failures <- newIORef (0 :: Int)
  let check name ok = do
        putStrLn ((if ok then "ok    " else "FAIL  ") ++ name)
        unless ok (modifyIORef' failures (+ 1))
      prop name p = do
        r <- quickCheckWithResult stdArgs {chatty = False, maxSuccess = 300} p
        check name (isSuccess r)
        unless (isSuccess r) (putStrLn (output r))
  mapM_ (uncurry check) modelFacts
  mapM_ (uncurry check) literalFacts
  mapM_ (uncurry check) funcFacts
  mapM_ (uncurry check) effectFacts
  mapM_ (uncurry check) exhaustiveLevel2
  prop "generated programs type-check and are UB-free after repair" prop_programsSound
  prop "generated constants spell the intended value and type" prop_literals
  prop "level-2 forms are UB-free and modular at x86-64 widths" prop_level2Wide
  n <- readIORef failures
  unless (n == 0) (putStrLn (show n ++ " failures") >> exitFailure)

t64 :: Target
t64 = x86_64

modelFacts :: [(String, Bool)]
modelFacts =
  [ ("promote _Bool = int", promote t64 KBool == KInt)
  , ("promote unsigned short = int", promote t64 KUShort == KInt)
  , ("promote unsigned int = unsigned int", promote t64 KUInt == KUInt)
  , ("tiny8: promote unsigned short = unsigned int", promote tiny8 KUShort == KUInt)
  , ("unsigned int, long -> long", usualArith t64 KUInt KLong == KLong)
  , ("unsigned long, long long -> unsigned long long", usualArith t64 KULong KLLong == KULLong)
  , ("int, unsigned int -> unsigned int", usualArith t64 KInt KUInt == KUInt)
  , ("unsigned char, unsigned short -> int", usualArith t64 KUChar KUShort == KInt)
  , ("unsigned int, long long -> long long", usualArith t64 KUInt KLLong == KLLong)
  , ("char, char -> int", usualArith t64 KChar KChar == KInt)
  , ("(signed char)200 = -56", convertTo t64 KSChar 200 == -56)
  , ("(unsigned)-1 = UINT_MAX", convertTo t64 KUInt (-1) == 4294967295)
  , ("(_Bool)256 = 1", convertTo t64 KBool 256 == 1)
  , ("(int)2^31 = INT_MIN", convertTo t64 KInt (2 ^ (31 :: Int)) == -(2 ^ (31 :: Int)))
  , ("sizeof(int *[3]) = 24", sizeOf t64 (TArray (TPtr (TInt KInt)) 3) == 24)
  , ("sizeof(int (*)[3]) = 8", sizeOf t64 (TPtr (TArray (TInt KInt) 3)) == 8)
  , ("alignof(short[5]) = 2", alignOf t64 (TArray (TInt KShort) 5) == 2)
  , ("long unsigned long", specifiersKind ["long", "unsigned", "long"] == Just KULLong)
  , ("int short signed", specifiersKind ["int", "short", "signed"] == Just KShort)
  , ("long long long is invalid", isNothing (specifiersKind ["long", "long", "long"]))
  , ("plain char is signed on x86-64", isSigned t64 KChar)
  ]

literalFacts :: [(String, Bool)]
literalFacts =
  [ lit' "2147483648" (Just (2147483648, KLong))
  , lit' "0x80000000" (Just (2147483648, KUInt))
  , lit' "4294967296" (Just (4294967296, KLong))
  , lit' "0xFFFFFFFFFFFFFFFF" (Just (18446744073709551615, KULong))
  , lit' "9223372036854775808" Nothing
  , lit' "9223372036854775808u" (Just (9223372036854775808, KULong))
  , lit' "1'000" (Just (1000, KInt))
  , lit' "0b1'0" (Just (2, KInt))
  , lit' "0'7" (Just (7, KInt))
  , lit' "017" (Just (15, KInt))
  , lit' "0" (Just (0, KInt))
  , lit' "0x'1" Nothing
  , lit' "1''0" Nothing
  , lit' "1'" Nothing
  , lit' "08" Nothing
  , lit' "0xFFu" (Just (255, KUInt))
  , lit' "10LL" (Just (10, KLLong))
  , lit' "10lu" (Just (10, KULong))
  , lit' "10uLL" (Just (10, KULLong))
  , lit' "10Ll" Nothing
  , lit' "10ulu" Nothing
  , lit' "0x7fffffffffffffffll" (Just (9223372036854775807, KLLong))
  , lit' "0x8000000000000000ll" (Just (9223372036854775808, KULLong))
  ]
  where
    lit' s want = ("constant " ++ s, literalTypeOf t64 s == want)

-- | Every level-2 form, for every operand value of 8-bit types on 'tiny8':
-- never UB, and equal to the original wherever the original is defined
-- (and to the modular result where it is not).
exhaustiveLevel2 :: [(String, Bool)]
exhaustiveLevel2 =
  [ ("exhaustive tiny8 level 2: " ++ show op ++ " " ++ show ka ++ " " ++ show kb, all (ok op ka kb) (pairsOf ka kb))
  | (op, kinds) <-
      [ (Add, arithPairs)
      , (Sub, arithPairs)
      , (Mul, arithPairs)
      , (Div, arithPairs)
      , (Mod, arithPairs)
      , (Shl, shiftPairs)
      , (Shr, shiftPairs)
      ]
  , (ka, kb) <- kinds
  ]
    ++ [ ("exhaustive tiny8 level 2: negation " ++ show k, all (negOk k) (values k))
       | k <- [KInt, KSChar, KChar, KUInt]
       ]
  where
    t = tiny8
    arithPairs = [(KInt, KInt), (KUInt, KUInt), (KInt, KUInt), (KChar, KShort), (KBool, KUChar), (KSChar, KInt)]
    shiftPairs = [(KInt, KInt), (KUInt, KInt), (KChar, KUInt), (KInt, KBool), (KUChar, KSChar)]
    values k = [kindMin t k .. kindMax t k]
    pairsOf ka kb = [(a, b) | a <- values ka, b <- values kb]
    tenv ka kb = Map.fromList [("a", TInt ka), ("b", TInt kb)]
    var k x = Expr (TInt k) (Var x)
    ok op ka kb (a, b) =
      let orig = binary t op (var ka "a") (var kb "b")
          venv = Map.fromList [("a", a), ("b", b)]
          run = eval t (tenv ka kb) venv
          c = valueKind orig
          pl = promote t ka
          n = convertTo t (promote t kb) b `mod` toInteger (intBits t pl)
          modular = case op of
            Add -> Just (convertTo t c (a + b))
            Sub -> Just (convertTo t c (a - b))
            Mul -> Just (convertTo t c (a * b))
            Shl -> Just (convertTo t pl (a * 2 ^ n))
            Shr -> Just (a `div` 2 ^ n)
            _ -> Nothing
       in case level2 t orig of
            Nothing -> either (const False) (const True) (run orig) -- no form: must never be UB
            Just form ->
              case (run form, run orig) of
                (Left _, _) -> False
                (Right v, Right v0) -> v == v0 && checkAnnotations t (tenv ka kb) form == Right ()
                (Right v, Left _) -> maybe True (== v) modular
    negOk k a =
      let orig = unary t Neg (var k "a")
          p = promote t k
          tenv1 = Map.fromList [("a", TInt k)]
          run = eval t tenv1 (Map.fromList [("a", a)])
       in case level2 t orig of
            Nothing -> either (const False) (const True) (run orig)
            Just form -> run form == Right (convertTo t p (negate a))

prop_programsSound :: Property
prop_programsSound = forAllBlind (genProgram t64 defaultConfig {cfgExprs = 10}) $ \case
  Left err -> counterexample err False
  Right gr ->
    let prog = grProgram gr
     in conjoin
          [ counterexample "checkProgram" (checkProgram t64 prog === Right ())
          , counterexample "expected output" (either (const False) (const True) (expectedOutput t64 prog))
          , counterexample "probes" (checkProbeProgram t64 (grProbe gr) === Right ())
          ]

funcFacts :: [(String, Bool)]
funcFacts =
  [ ("narrow return truncates signed char", expectedLines t64 narrowProg == Right [18446744073709551560])
  , ("8-arg helper function sums all args", expectedLines t64 wideProg == Right [36])
  ]
  where
    fnNarrow =
      FuncDef
        "f_sc"
        (typeName (TInt KSChar))
        [("p0", typeName (TInt KInt))]
        []
        []
        (Expr (TInt KInt) (Var "p0"))
    narrowProg =
      Program
        [fnNarrow]
        []
        [SPrint (Expr (TInt KSChar) (Call "f_sc" [lit t64 KInt 200]))]
    p8 = [("p" ++ show i, typeName (TInt KInt)) | i <- [0 .. 7 :: Int]]
    sumExpr = foldl1 (binary t64 Add) [Expr (TInt KInt) (Var p) | (p, _) <- p8]
    fnWide = FuncDef "f_8" (typeName (TInt KInt)) p8 [] [] sumExpr
    wideProg =
      Program
        [fnWide]
        []
        [SPrint (Expr (TInt KInt) (Call "f_8" [lit t64 KInt i | i <- [1 .. 8]]))]

effectFacts :: [(String, Bool)]
effectFacts =
  [ ("narrow signed char += truncates", evalEff (CompoundAssign "sc" Add (lit t64 KInt 100)) == Right (-56, -56))
  , ("postfix ++ returns old and updates", evalEff (IncDec Post Inc "sc") == Right (100, 101))
  , ("short-circuit && skips rhs side effect", evalShort (Binary LogAnd (lit t64 KInt 0) preInc) == Right (0, 100))
  , ("unsequenced x + x++ rejected", isLeft (checkSequencing (binary t64 Add vSc postInc)))
  , ("sequenced (x++, x + 1) accepted", isRight (checkSequencing seqComma))
  ]
  where
    te = Map.fromList [("sc", TInt KSChar)]
    ve = Map.fromList [("sc", 100)]
    vSc = Expr (TInt KSChar) (Var "sc")
    preInc = Expr (TInt KSChar) (IncDec Pre Inc "sc")
    postInc = Expr (TInt KSChar) (IncDec Post Inc "sc")
    seqComma = Expr (TInt KInt) (Comma postInc (binary t64 Add vSc (lit t64 KInt 1)))
    isLeft = either (const True) (const False)
    isRight = either (const False) (const True)
    evalEff n = (\(v, _, ve') -> (v, ve' Map.! "sc")) <$> evalStateWith t64 Map.empty te ve (Expr (TInt KSChar) n)
    evalShort n = (\(v, _, ve') -> (v, ve' Map.! "sc")) <$> evalStateWith t64 Map.empty te ve (Expr (TInt KInt) n)

prop_literals :: Property
prop_literals = forAll (elements [KInt, KUInt, KLong, KULong, KLLong, KULLong]) $ \k ->
  let env = Env t64 defaultConfig [] [] False [] 0 0
      gen = do
        x <- genValueIn 0 (kindMax t64 k)
        l <- genLiteralOfValue env k x
        pure (x, l)
   in forAll gen $ \(v, e) -> case exprNode e of
        Lit s -> counterexample s (literalTypeOf t64 s === Just (v, k))
        _ -> counterexample "not a literal" False

prop_level2Wide :: Property
prop_level2Wide =
  forAll ((,,) <$> elements [Add, Sub, Mul, Div, Mod, Shl, Shr] <*> genKind <*> genKind) $ \(op, ka, kb) ->
    forAll ((,) <$> genValue t64 ka <*> genValue t64 kb) $ \(a, b) ->
      let tenv = Map.fromList [("a", TInt ka), ("b", TInt kb)]
          venv = Map.fromList [("a", a), ("b", b)]
          orig = binary t64 op (Expr (TInt ka) (Var "a")) (Expr (TInt kb) (Var "b"))
       in case level2 t64 orig of
            Nothing -> property True
            Just form ->
              counterexample (show form) $
                case (eval t64 tenv venv form, eval t64 tenv venv orig) of
                  (Left f, _) -> counterexample (show f) False
                  (Right v, Right v0) -> v === v0
                  (Right _, Left _) -> property True
