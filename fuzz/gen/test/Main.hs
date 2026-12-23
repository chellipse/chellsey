module Main (main) where

import Control.Monad (unless)
import Data.IORef
import Data.List (nub)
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
  mapM_ (uncurry check) memFacts
  mapM_ (uncurry check) conversionFacts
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
    ++ structFacts

-- | Struct/union layout facts measured from gcc on x86-64 (SysV):
-- A{char,int,char,long} is 24/8 with l at 16; the union is 16/8;
-- nested H{struct{int,char},char} is 12 with z at 8.
structFacts :: [(String, Bool)]
structFacts =
  let structA = TStruct [("c", TInt KChar), ("i", TInt KInt), ("d", TInt KChar), ("l", TInt KLong)]
      unionU = TUnion [("i", TInt KInt), ("c", TArray (TInt KChar) 9), ("l", TInt KLong)]
      structH = TStruct [("in", TStruct [("x", TInt KInt), ("y", TInt KChar)]), ("z", TInt KChar)]
   in [ ("sizeof struct{char,int,char,long} = 24", sizeOf t64 structA == 24)
      , ("alignof struct A = 8", alignOf t64 structA == 8)
      , ("offsetof A.l = 16", fieldOffsetOf t64 structA "l" == Just 16)
      , ("sizeof union{int,char[9],long} = 16", sizeOf t64 unionU == 16)
      , ("sizeof nested H = 12, offsetof z = 8", sizeOf t64 structH == 12 && fieldOffsetOf t64 structH "z" == Just 8)
      , ("struct type name spelling checks", checkTypeName (typeName structA) == Right ())
      , ("member type infers field type", let te = Map.fromList [("s", structA)] in inferType t64 te (Expr (TInt KLong) (Member (Expr structA (Var "s")) "l")) == Right (TInt KLong))
      , ("bit-field struct sizes match gcc probes", sizeOf t64 bfB == 12 && sizeOf t64 bfD == 16 && sizeOf t64 bfE == 4)
      , ("bit-field s:9 straddles at bit 7", fieldLayoutOf t64 bfE "s" == Just (0, 7, Just 9, TBitField (TInt KInt) 9))
      , ("unsigned:30 promotes to int", bfPromotedKind t64 KUInt 30 == KInt && bfPromotedKind t64 KUInt 32 == KUInt && bfPromotedKind t64 KBool 1 == KInt)
      ]
  where
    bfB = TStruct [("a", TBitField (TInt KUInt) 3), ("b", TBitField (TInt KUInt) 30), ("c", TBitField (TInt KUInt) 5)]
    bfD = TStruct [("a", TBitField (TInt KLong) 10), ("b", TBitField (TInt KLong) 40), ("c", TBitField (TInt KChar) 7), ("e", TBitField (TInt KBool) 1), ("f", TBitField (TInt KULong) 63)]
    bfE = TStruct [("c", TBitField (TInt KChar) 7), ("s", TBitField (TInt KInt) 9), ("u", TBitField (TInt KUInt) 3)]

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
        []
        [SPrint (Expr (TInt KSChar) (Call "f_sc" [lit t64 KInt 200]))]
    p8 = [("p" ++ show i, typeName (TInt KInt)) | i <- [0 .. 7 :: Int]]
    sumExpr = foldl1 (binary t64 Add) [Expr (TInt KInt) (Var p) | (p, _) <- p8]
    fnWide = FuncDef "f_8" (typeName (TInt KInt)) p8 [] [] sumExpr
    wideProg =
      Program
        [fnWide]
        []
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
    getSc m = case Map.lookup "sc" m of Just (MVInt v) -> v; _ -> -999
    evalEff n = (\(v, _, ve') -> (v, getSc ve')) <$> evalStateWith t64 Map.empty te (Map.map MVInt ve) (Expr (TInt KSChar) n)
    evalShort n = (\(v, _, ve') -> (v, getSc ve')) <$> evalStateWith t64 Map.empty te (Map.map MVInt ve) (Expr (TInt KInt) n)

-- | Every cast between integer kinds, at boundary values of the source
-- kind, converts exactly as the model says (gcc's modular/_Bool rules) and
-- type-checks; narrowing stores through assignment convert identically.
conversionFacts :: [(String, Bool)]
conversionFacts =
  [ ("cast " ++ show a ++ " -> " ++ show b ++ " at boundaries", all (castOk a b) (valuesOf a))
  | a <- allKinds
  , b <- allKinds
  ]
    ++ [ ("narrowing store to " ++ show b ++ " converts", all (storeOk b) (valuesOf KULLong))
       | b <- allKinds
       ]
  where
    valuesOf k = nub (filter (inRange t64 k) [kindMin t64 k, kindMax t64 k, 0, 1, -1, 2, -2])
    castOk a b v =
      let te = Map.fromList [("x", TInt a)]
          me = Map.fromList [("x", MVInt v)]
          e = Expr (TInt b) (Cast (typeName (TInt b)) (Expr (TInt a) (Var "x")))
       in eval t64 te (Map.fromList [("x", v)]) e == Right (convertTo t64 b v)
            && checkAnnotations t64 te e == Right ()
            && evalWith t64 Map.empty te me e == Right (convertTo t64 b v)
    storeOk b v =
      let te = Map.fromList [("x", TInt KULLong), ("y", TInt b)]
          me = Map.fromList [("x", MVInt v), ("y", MVInt 0)]
          e = Expr (TInt b) (Assign "y" (Expr (TInt KULLong) (Var "x")))
       in case evalStateWith t64 Map.empty te me e of
            Right (rv, _, me') -> rv == convertTo t64 b v && me' == Map.insert "y" (MVInt (convertTo t64 b v)) me
            Left _ -> False

memFacts :: [(String, Bool)]
memFacts =
  [ ("deref write updates aliased local", expectedLines t64 aliasProg == Right [42, 42])
  , ("array element read/write", expectedLines t64 arrProg == Right [250])
  , ("unsequenced *p + x++ rejected", either (const True) (const False) (checkSequencing unseqDeref))
  , ("2-D array element read/write (flat offset)", expectedLines t64 arr2Prog == Right [77])
  , ("global array zero-initialized and writable", expectedLines t64 globProg == Right [0, 99])
  , ("pointer to array element via row + offset", expectedLines t64 rowPtrProg == Right [55])
  , ("helper stores through pointer parameter into caller", expectedLines t64 ptrParamProg == Right [0, 123])
  , ("array passed to helper pointer parameter", expectedLines t64 arrParamProg == Right [9])
  , ("cross-object pointer equality is defined (unequal)", crossEqOk)
  , ("cross-object pointer relational is UB", crossRelOk)
  , ("one-past-the-end pointer arithmetic is defined", onePastOk)
  , ("pointer arithmetic past one-past-the-end is UB", pastEndOk)
  , ("unsequenced *p + f(p) rejected", either (const True) (const False) (checkSequencing unseqCall))
  , ("switch fallthrough then break", expectedLines t64 switchProg == Right [20])
  , ("while loop counts to bound", expectedLines t64 whileProg == Right [3])
  , ("do-while executes body once", expectedLines t64 doProg == Right [11])
  , ("forward goto skips a statement", expectedLines t64 gotoFwdProg == Right [1])
  , ("backward goto loop counts to bound", expectedLines t64 gotoBackProg == Right [3])
  , ("continue skips one for iteration", expectedLines t64 contProg == Right [4])
  , ("break outside loop/switch rejected", either (const True) (const False) (checkProgram t64 breakBadProg))
  , ("struct member assign/read and struct copy", expectedLines t64 structProg == Right [42, 42, 65] && checkProgram t64 structProg == Right ())
  , ("helper stores through struct pointer parameter", expectedLines t64 structPtrProg == Right [0, 99])
  , ("helper returns struct by value", expectedLines t64 structRetProg == Right [77] && checkProgram t64 structRetProg == Right ())
  , ("bit-field writes truncate, reads sign-extend", expectedLines t64 bfProg == Right [7, 18446744073709551360, 1073741823] && checkProgram t64 bfProg == Right ())
  ]
  where
    isUB e = either (const True) (const False) e
    arrMap = Map.fromList [("a", MVArr (Map.fromList [(0, 10), (1, 20), (2, 30)]) 3)]
    arrTenv = Map.fromList [("a", TArray (TInt KInt) 3)]
    ptrVar name ty = Expr (TPtr ty) (Var name)
    crossEqOk =
      let e = Expr (TInt KInt) (Binary Eq (ptrVar "a" (TInt KInt)) (Expr (TPtr (TInt KInt)) (AddrOf (Expr (TInt KInt) (Var "x")))))
          te = Map.insert "x" (TInt KInt) arrTenv
          me = Map.insert "x" (MVInt 5) arrMap
       in evalWith t64 Map.empty te me e == Right 0
    crossRelOk =
      let e = Expr (TInt KInt) (Binary Lt (ptrVar "a" (TInt KInt)) (Expr (TPtr (TInt KInt)) (AddrOf (Expr (TInt KInt) (Var "x")))))
          te = Map.insert "x" (TInt KInt) arrTenv
          me = Map.insert "x" (MVInt 5) arrMap
       in isUB (evalWith t64 Map.empty te me e)
    isPtrUBPtrOutOfBounds e = case evalValStateWith t64 Map.empty arrTenv arrMap e of
      Left (UB _ PtrOutOfBounds) -> True
      _ -> False
    onePastOk =
      let e = Expr (TPtr (TInt KInt)) (Binary Add (Expr (TArray (TInt KInt) 3) (Var "a")) (lit t64 KInt 3))
       in either (const False) (const True) (evalValStateWith t64 Map.empty arrTenv arrMap e)
    pastEndOk =
      let e = Expr (TPtr (TInt KInt)) (Binary Add (Expr (TArray (TInt KInt) 3) (Var "a")) (lit t64 KInt 4))
       in isPtrUBPtrOutOfBounds e
    unseqCall =
      binary
        t64
        Add
        (Expr (TInt KInt) (Deref (ptrVar "p" (TInt KInt))))
        (Expr (TInt KInt) (Call "f" [ptrVar "p" (TInt KInt)]))
    intVar n = VarDecl n (typeName (TInt KInt)) (Just (lit t64 KInt 0)) False
    ivar n = Expr (TInt KInt) (Var n)
    iassign n e = SAssign n e
    switchProg =
      Program [] [] [intVar "i", VarDecl "i2" (typeName (TInt KInt)) (Just (lit t64 KInt 1)) False]
        [ SSwitch (ivar "i2") [(constExpr t64 KInt 1, [iassign "i" (lit t64 KInt 10)]), (constExpr t64 KInt 2, [iassign "i" (lit t64 KInt 20), SBreak]), (constExpr t64 KInt 3, [iassign "i" (lit t64 KInt 30)])] [iassign "i" (lit t64 KInt 40)]
        , SPrint (ivar "i")
        ]
    whileProg =
      Program [] [] [intVar "i"]
        [ SWhile (binary t64 Lt (ivar "i") (lit t64 KInt 3)) [iassign "i" (binary t64 Add (ivar "i") (lit t64 KInt 1))]
        , SPrint (ivar "i")
        ]
    doProg =
      Program [] [] [VarDecl "i" (typeName (TInt KInt)) (Just (lit t64 KInt 10)) False]
        [ SDoWhile [iassign "i" (binary t64 Add (ivar "i") (lit t64 KInt 1))] (binary t64 Lt (ivar "i") (lit t64 KInt 3))
        , SPrint (ivar "i")
        ]
    gotoFwdProg =
      Program [] [] [intVar "i"]
        [ iassign "i" (lit t64 KInt 1)
        , SGoto "L"
        , iassign "i" (lit t64 KInt 2)
        , SLabel "L" (SPrint (ivar "i"))
        ]
    gotoBackProg =
      Program [] [] [intVar "i"]
        [ SLabel "L" (iassign "i" (binary t64 Add (ivar "i") (lit t64 KInt 1)))
        , SIf (binary t64 Lt (ivar "i") (lit t64 KInt 3)) [SGoto "L"] []
        , SPrint (ivar "i")
        ]
    contProg =
      Program [] [] [intVar "i"]
        [ SFor "k0" 5 [SIf (binary t64 Eq (ivar "k0") (lit t64 KInt 2)) [SContinue] [], iassign "i" (binary t64 Add (ivar "i") (lit t64 KInt 1))]
        , SPrint (ivar "i")
        ]
    breakBadProg = Program [] [] [] [SBreak]
    sType = TStruct [("a", TInt KInt), ("b", TInt KChar)]
    sVar n = Expr sType (Var n)
    sMember n f = Expr (TInt KInt) (Member (sVar n) f)
    structProg =
      Program [] [] [VarDecl "s" (typeName sType) Nothing False, VarDecl "s2" (typeName sType) Nothing False]
        [ SLvalueAssign (Expr (TInt KInt) (Member (sVar "s") "a")) (lit t64 KInt 42)
        , SLvalueAssign (Expr (TInt KChar) (Member (sVar "s") "b")) (lit t64 KInt 65)
        , SPrint (sMember "s" "a")
        , SLvalueAssign (sVar "s2") (sVar "s")
        , SPrint (sMember "s2" "a")
        , SPrint (Expr (TInt KChar) (Member (sVar "s2") "b"))
        ]
    structPtrProg =
      Program
        [FuncDef "fstoreS" (typeName (TInt KInt)) [("p", typeName (TPtr sType))] [] [SLvalueAssign (Expr (TInt KInt) (Member (Expr (TPtr sType) (Var "p")) "a")) (lit t64 KInt 99)] (lit t64 KInt 0)]
        []
        [VarDecl "s" (typeName sType) Nothing False]
        [ SPrint (Expr (TInt KInt) (Call "fstoreS" [Expr (TPtr sType) (AddrOf (sVar "s"))]))
        , SPrint (sMember "s" "a")
        ]
    structRetProg =
      Program
        [FuncDef "fmake" (typeName sType) [] [VarDecl "r" (typeName sType) Nothing False] [SLvalueAssign (Expr (TInt KInt) (Member (sVar "r") "a")) (lit t64 KInt 77)] (sVar "r")]
        []
        [VarDecl "s" (typeName sType) Nothing False]
        [ SLvalueAssign (sVar "s") (Expr sType (Call "fmake" []))
        , SPrint (sMember "s" "a")
        ]
    bfType = TStruct [("a", TBitField (TInt KUInt) 3), ("b", TBitField (TInt KInt) 9), ("c", TBitField (TInt KUInt) 30)]
    bfVar n = Expr bfType (Var n)
    bfMember n f = Expr (TInt KInt) (Member (bfVar n) f)
    bfProg =
      Program [] [] [VarDecl "s" (typeName bfType) Nothing False]
        [ SLvalueAssign (bfMember "s" "a") (lit t64 KInt 7)
        , SLvalueAssign (bfMember "s" "b") (constExpr t64 KInt (-256))
        , SLvalueAssign (bfMember "s" "c") (constExpr t64 KInt (-1))
        , SPrint (bfMember "s" "a")
        , SPrint (bfMember "s" "b")
        , SPrint (bfMember "s" "c")
        ]
    aliasProg =
      Program
        []
        []
        [ VarDecl "x" (typeName (TInt KInt)) (Just (lit t64 KInt 1)) False
        , VarDecl "p" (typeName (TPtr (TInt KInt))) (Just (Expr (TPtr (TInt KInt)) (AddrOf (Expr (TInt KInt) (Var "x"))))) False
        ]
        [ SDerefAssign "p" (lit t64 KInt 42)
        , SPrint (Expr (TInt KInt) (Var "x"))
        , SPrint (Expr (TInt KInt) (Deref (Expr (TPtr (TInt KInt)) (Var "p"))))
        ]
    arrProg =
      Program
        []
        []
        [VarDecl "a" (typeName (TArray (TInt KUChar) 3)) Nothing False]
        [ SIndexAssign "a" [3] [lit t64 KInt 1] (lit t64 KInt 250)
        , SPrint (Expr (TInt KUChar) (Index (Expr (TArray (TInt KUChar) 3) (Var "a")) [3] [lit t64 KInt 1]))
        ]
    arr2Prog =
      Program
        []
        []
        [VarDecl "a" (typeName (TArray (TArray (TInt KInt) 3) 2)) Nothing False]
        [ SIndexAssign "a" [2, 3] [lit t64 KInt 1, lit t64 KInt 2] (lit t64 KInt 77)
        , SPrint (Expr (TInt KInt) (Index (Expr (TArray (TArray (TInt KInt) 3) 2) (Var "a")) [2, 3] [lit t64 KInt 1, lit t64 KInt 2]))
        ]
    globProg =
      Program
        []
        [VarDecl "garr" (typeName (TArray (TInt KInt) 2)) Nothing False]
        []
        [ SPrint (Expr (TInt KInt) (Index (Expr (TArray (TInt KInt) 2) (Var "garr")) [2] [lit t64 KInt 0]))
        , SIndexAssign "garr" [2] [lit t64 KInt 1] (lit t64 KInt 99)
        , SPrint (Expr (TInt KInt) (Index (Expr (TArray (TInt KInt) 2) (Var "garr")) [2] [lit t64 KInt 1]))
        ]
    rowPtrProg =
      Program
        []
        []
        [VarDecl "a" (typeName (TArray (TArray (TInt KInt) 3) 2)) Nothing False]
        [ SIndexAssign "a" [2, 3] [lit t64 KInt 1, lit t64 KInt 0] (lit t64 KInt 55)
        , SPrint
            ( Expr
                (TInt KInt)
                ( Deref
                    ( Expr
                        (TPtr (TInt KInt))
                        ( Binary
                            Add
                            (Expr (TArray (TInt KInt) 3) (Index (Expr (TArray (TArray (TInt KInt) 3) 2) (Var "a")) [2, 3] [lit t64 KInt 1]))
                            (lit t64 KInt 0)
                        )
                    )
                )
            )
        ]
    ptrParamProg =
      Program
        [ FuncDef
            "fstore"
            (typeName (TInt KInt))
            [("p", typeName (TPtr (TInt KInt)))]
            []
            [SDerefAssign "p" (lit t64 KInt 123)]
            (lit t64 KInt 0)
        ]
        []
        [VarDecl "x" (typeName (TInt KInt)) (Just (lit t64 KInt 1)) False]
        [ SPrint (Expr (TInt KInt) (Call "fstore" [Expr (TPtr (TInt KInt)) (AddrOf (Expr (TInt KInt) (Var "x")))]))
        , SPrint (Expr (TInt KInt) (Var "x"))
        ]
    arrParamProg =
      Program
        [ FuncDef
            "fread"
            (typeName (TInt KInt))
            [("p", typeName (TPtr (TInt KInt)))]
            []
            []
            (Expr (TInt KInt) (Deref (Expr (TPtr (TInt KInt)) (Var "p"))))
        ]
        []
        [VarDecl "a" (typeName (TArray (TInt KInt) 3)) Nothing False]
        [ SIndexAssign "a" [3] [lit t64 KInt 0] (lit t64 KInt 9)
        , SPrint (Expr (TInt KInt) (Call "fread" [Expr (TArray (TInt KInt) 3) (Var "a")]))
        ]
    unseqDeref =
      binary
        t64
        Add
        (Expr (TInt KInt) (Deref (Expr (TPtr (TInt KInt)) (Var "p"))))
        (Expr (TInt KInt) (IncDec Post Inc "x"))

prop_literals :: Property
prop_literals = forAll (elements [KInt, KUInt, KLong, KULong, KLLong, KULLong]) $ \k ->
  let env = Env t64 defaultConfig [] [] False False [] 0 0 [] []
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
