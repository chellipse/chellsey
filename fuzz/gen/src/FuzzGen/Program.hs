{-# LANGUAGE OverloadedStrings #-}

-- | Whole programs: locals of every integer type, N printed expressions,
-- and the expected output. Also the @_Generic@ type-probe programs.
--
-- chellsey has no printf and no string literals, so every value goes
-- through @print_hex@, a shift-and-mask loop over putchar that prints the
-- value converted to unsigned long long as 16 hex digits and a newline.
module FuzzGen.Program
  ( VarDecl (..)
  , Program (..)
  , ProbeProgram (..)
  , GenResult (..)
  , typeEnvOf
  , valueEnvOf
  , checkProgram
  , expectedOutput
  , expectedLines
  , formatHex
  , genProgram
  , genProbeProgram
  , probeExpected
  , probeTypes
  , probeIndices
  , checkProbeProgram
  , renderProgram
  , renderProbeProgram
  , runGenWithSeed
  )
where

import Control.Monad (forM, forM_, replicateM, unless, void)
import Data.List (nub, sort)
import Data.Map.Strict qualified as Map
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Gen
import FuzzGen.Interp
import FuzzGen.PrettyC
import FuzzGen.Repair
import FuzzGen.TypeCheck
import Numeric (showHex)
import Prettyprinter
import Test.QuickCheck (Gen, choose, elements, frequency)
import Test.QuickCheck.Gen (unGen)
import Test.QuickCheck.Random (mkQCGen)

data VarDecl = VarDecl
  { vdName :: String
  , vdTypeName :: TypeName
  , vdInit :: Maybe Expr
  }
  deriving (Eq, Show)

data Program = Program
  { progVars :: [VarDecl]
  , progExprs :: [Expr]
  }
  deriving (Eq, Show)

-- | Each probe prints the index of its static type in 'probeTypes'.
data ProbeProgram = ProbeProgram
  { probeVars :: [VarDecl]
  , probeExprs :: [Expr]
  }
  deriving (Eq, Show)

data GenResult = GenResult
  { grProgram :: Program
  , grProbe :: ProbeProgram
  , grRepairs :: [RepairEvent]
  }

-- | Run a generator deterministically: the same seed gives the same value
-- (for a fixed QuickCheck version).
runGenWithSeed :: Int -> Gen a -> a
runGenWithSeed seed g = unGen g (mkQCGen seed) 30

typeEnvOf :: [VarDecl] -> TypeEnv
typeEnvOf vs = Map.fromList [(vdName v, tnType (vdTypeName v)) | v <- vs]

-- | Variable values: each initializer evaluated and converted to the
-- variable's type (6.7.10, as by assignment).
valueEnvOf :: Target -> [VarDecl] -> Either String ValueEnv
valueEnvOf t vs = Map.fromList . concat <$> mapM one vs
  where
    one (VarDecl x (TypeName _ (TInt k)) (Just e)) = case eval t Map.empty Map.empty e of
      Right v -> Right [(x, convertTo t k v)]
      Left f -> Left ("initializer of " ++ x ++ ": " ++ show f)
    one _ = Right []

-- | The type checker over a whole program: every annotation, every type
-- name, and every initializer.
checkProgram :: Target -> Program -> Either String ()
checkProgram t (Program vs es) = do
  forM_ vs $ \(VarDecl x tn ini) -> do
    either (\m -> Left (x ++ ": " ++ m)) pure (checkTypeName tn)
    forM_ ini $ \e -> either (Left . showErr ("initializer of " ++ x)) pure (checkAnnotations t Map.empty e)
  forM_ (zip [0 :: Int ..] es) $ \(i, e) ->
    either (Left . showErr ("expression " ++ show i)) pure (checkAnnotations t (typeEnvOf vs) e)
  where
    showErr what (TypeError p m) = what ++ " at " ++ show p ++ ": " ++ m

-- | The printed values (before hex formatting).
expectedLines :: Target -> Program -> Either String [Integer]
expectedLines t (Program vs es) = do
  venv <- valueEnvOf t vs
  forM es $ \e -> case eval t (typeEnvOf vs) venv e of
    Right v -> Right (convertTo t KULLong v)
    Left f -> Left (show f)

expectedOutput :: Target -> Program -> Either String String
expectedOutput t p = concatMap ((++ "\n") . formatHex) <$> expectedLines t p

formatHex :: Integer -> String
formatHex v = let h = showHex v "" in replicate (16 - length h) '0' ++ h

-- | Locals: one to three of every integer kind, initialized from a constant
-- expression (sometimes out of the kind's range: an implementation-defined
-- conversion that gcc defines as wrapping).
genVars :: Env -> Gen [VarDecl]
genVars env = fmap concat . forM allKinds $ \k -> do
  n <- choose (1, 3)
  forM [0 .. n - 1] $ \i -> do
    let t = envTarget env
    v <- frequency [(6, genValue t k), (1, genValue t KLLong)]
    ini <- initializer t v
    ws <- genSpelling k
    pure (VarDecl (kindAbbrev k ++ show (i :: Int)) (TypeName ws (TInt k)) (Just ini))
  where
    initializer t v
      | v >= 0 = genKindFor t v >>= \lk -> genLiteralOfValue env lk v
      | otherwise = do
          -- -C, for a constant C of any type (int or wider, perhaps
          -- unsigned) that holds the magnitude; negation and the conversion
          -- to the variable's type are then exact or modular, never UB.
          lk <- genKindFor t (negate v)
          c <- genLiteralOfValue env lk (negate v)
          pure (Expr (TInt (promote t lk)) (Unary Neg c))
    genKindFor t v = elements [k | k <- [KInt, KUInt, KLong, KULong, KLLong, KULLong], inRange t k v]

-- | A runnable program, already UB-repaired, plus its type-probe twin.
genProgram :: Target -> GenConfig -> Gen (Either String GenResult)
genProgram t cfg = do
  let env0 = Env t cfg [] (cfgMaxDepth cfg)
  vars <- genVars env0
  let env = env0 {envVars = [(vdName v, tnType (vdTypeName v)) | v <- vars]}
      tenv = typeEnvOf vars
  case valueEnvOf t vars of
    Left err -> pure (Left err)
    Right venv -> do
      results <- replicateM (cfgExprs cfg) $ do
        k <- genKind
        depth <- choose (1, cfgMaxDepth cfg)
        e <- genExpr env {envDepth = depth} (TInt k)
        case checkAnnotations t tenv e of
          Left err -> pure (Left ("generator produced an ill-typed expression: " ++ show err))
          Right () -> repairExpr t tenv venv (cfgSkipToLevel2 cfg) e
      case sequence results of
        Left err -> pure (Left err)
        Right pairs -> do
          let prog = Program vars (map fst pairs)
          probe <- genProbeProgram env prog
          pure $ do
            checkProgram t prog
            checkProbeProgram t probe
            unless (null (progExprs prog)) (void (expectedOutput t prog))
            pure (GenResult prog probe (concatMap snd pairs))

-- | Probes: every subexpression of the runnable program's (repaired)
-- expressions, plus some unevaluated expressions over pointers and arrays.
genProbeProgram :: Env -> Program -> Gen ProbeProgram
genProbeProgram env prog = do
  let ptrVars =
        [ VarDecl "p0" (typeName (TPtr (TInt KInt))) Nothing
        , VarDecl "p1" (typeName (TPtr (TInt KInt))) Nothing
        , VarDecl "p2" (typeName (TPtr (TInt KLong))) Nothing
        , VarDecl "p3" (typeName (TPtr (TInt KUChar))) Nothing
        , VarDecl "a0" (typeName (TArray (TInt KInt) 3)) Nothing
        , VarDecl "a1" (typeName (TArray (TInt KLong) 4)) Nothing
        , VarDecl "a2" (typeName (TArray (TInt KUChar) 5)) Nothing
        ]
      vars = progVars prog ++ ptrVars
      penv =
        env
          { envConfig = (envConfig env) {cfgPointers = True}
          , envVars = [(vdName v, tnType (vdTypeName v)) | v <- vars]
          }
  extra <- replicateM 8 $ do
    ty <- elements (map TInt [KInt, KLong, KULong] ++ pointerTypes penv)
    depth <- choose (1, 4)
    genExpr penv {envDepth = depth} ty
  let subs = [s | e <- progExprs prog ++ extra, (_, s) <- universe e]
  pure (ProbeProgram vars (nub subs))

-- | The static type each probe should report: its type after lvalue
-- conversion, which for these expressions is array decay.
probeExpected :: ProbeProgram -> [CType]
probeExpected = map (decay . exprType) . probeExprs

probeTypes :: ProbeProgram -> [CType]
probeTypes pp = nub (map TInt allKinds ++ sort (nub (probeExpected pp)))

-- Rendering.

prelude :: [Doc ann]
prelude =
  [ "int putchar(int);"
  , ""
  , "void print_hex(unsigned long long v)"
  , "{"
  , indent 4 $
      vsep
        [ "int i;"
        , "for (i = 60; i >= 0; i = i - 4) {"
        , indent 4 (vsep ["int d = (int)((v >> i) & 15);", "putchar(d < 10 ? 48 + d : 87 + d);"])
        , "}"
        , "putchar(10);"
        ]
  , "}"
  , ""
  ]

declDoc :: VarDecl -> Doc ann
declDoc (VarDecl x (TypeName ws ty) ini) =
  hsep (map pretty ws) <+> pretty (declarator ty x) <> maybe mempty (\e -> " =" <+> prettyExprAt 1 e) ini <> ";"

mainDoc :: [VarDecl] -> [Doc ann] -> Doc ann
mainDoc vs body =
  vsep
    [ "int main(void)"
    , "{"
    , indent 4 (vsep (map declDoc vs ++ body ++ ["return 0;"]))
    , "}"
    ]

printCall :: Doc ann -> Doc ann
printCall d = "print_hex(" <> d <> ");"

renderProgram :: Program -> String
renderProgram (Program vs es) =
  renderDoc (vsep (prelude ++ [mainDoc vs (map printExpr es)]) <> line)
  where
    toULL = Cast (typeName (TInt KULLong))
    printExpr e = printCall (prettyExprAt 1 (Expr (TInt KULLong) (toULL e)))

renderProbeProgram :: ProbeProgram -> String
renderProbeProgram pp =
  renderDoc (vsep (prelude ++ [mainDoc (probeVars pp) (map probe (probeExprs pp))]) <> line)
  where
    tys = probeTypes pp
    assocs = hsep (punctuate "," [typeNameDoc (typeName ty) <> ":" <+> pretty i | (i, ty) <- zip [0 :: Int ..] tys])
    probe e = printCall ("_Generic(" <> parens (prettyExpr e) <> "," <+> assocs <> ", default: 999)")

-- | The probe program's expected output: the index of each probe's type.
probeIndices :: ProbeProgram -> [Integer]
probeIndices pp = [toInteger (length (takeWhile (/= ty) (probeTypes pp))) | ty <- probeExpected pp]

-- | The type checker over a probe program.
checkProbeProgram :: Target -> ProbeProgram -> Either String ()
checkProbeProgram t pp =
  forM_ (zip [0 :: Int ..] (probeExprs pp)) $ \(i, e) ->
    either (\(TypeError p m) -> Left ("probe " ++ show i ++ " at " ++ show p ++ ": " ++ m)) pure $
      checkAnnotations t (typeEnvOf (probeVars pp)) e
