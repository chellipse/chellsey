{-# LANGUAGE OverloadedStrings #-}

-- | Whole programs: locals of every integer type, N printed expressions,
-- and the expected output. Also the @_Generic@ type-probe programs.
--
-- chellsey has no printf and no string literals, so every value goes
-- through @print_hex@, a shift-and-mask loop over putchar that prints the
-- value converted to unsigned long long as 16 hex digits and a newline.
module FuzzGen.Program
  ( VarDecl (..)
  , Stmt (..)
  , Program (..)
  , ProbeProgram (..)
  , GenResult (..)
  , progExprs
  , stmtExprs
  , stmtVars
  , stmtLoopVars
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

import Control.Monad (foldM, forM, forM_, replicateM, unless, void, when)
import Data.List (nub, sort)
import Data.Map.Strict qualified as Map
import Data.Maybe (fromMaybe)
import FuzzGen.Build (lit)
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
  , vdOpaque :: Bool
  }
  deriving (Eq, Show)

data Stmt
  = SPrint Expr
  | SAssign String Expr
  | SIf Expr [Stmt] [Stmt]
  | SFor String Int [Stmt]
  deriving (Eq, Show)

data Program = Program
  { progVars :: [VarDecl]
  , progStmts :: [Stmt]
  }
  deriving (Eq, Show)

stmtExprs :: Stmt -> [Expr]
stmtExprs = \case
  SPrint e -> [e]
  SAssign _ e -> [e]
  SIf c ts es -> c : concatMap stmtExprs ts ++ concatMap stmtExprs es
  SFor _ _ body -> concatMap stmtExprs body

progExprs :: Program -> [Expr]
progExprs = concatMap stmtExprs . progStmts

stmtVars :: Stmt -> [String]
stmtVars = nub . go
  where
    go = \case
      SPrint e -> varsOf e
      SAssign x e -> x : varsOf e
      SIf c ts es -> varsOf c ++ concatMap go ts ++ concatMap go es
      SFor iv _ body -> concatMap (filter (/= iv) . go) body

stmtLoopVars :: Stmt -> [String]
stmtLoopVars = \case
  SIf _ ts es -> concatMap stmtLoopVars ts ++ concatMap stmtLoopVars es
  SFor iv _ body -> iv : concatMap stmtLoopVars body
  _ -> []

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
    one (VarDecl x (TypeName _ (TInt k)) (Just e) _) = case eval t Map.empty Map.empty e of
      Right v -> Right [(x, convertTo t k v)]
      Left f -> Left ("initializer of " ++ x ++ ": " ++ show f)
    one _ = Right []

-- | The type checker over a whole program: every annotation, every type
-- name, every initializer, and every statement.
checkProgram :: Target -> Program -> Either String ()
checkProgram t (Program vs ss) = do
  forM_ vs $ \(VarDecl x tn ini _) -> do
    either (\m -> Left (x ++ ": " ++ m)) pure (checkTypeName tn)
    forM_ ini $ \e -> either (Left . showErr ("initializer of " ++ x)) pure (checkAnnotations t Map.empty e)
  checkStmts (typeEnvOf vs) ss
  where
    showErr what (TypeError p m) = what ++ " at " ++ show p ++ ": " ++ m
    checkE tenv what e = either (Left . showErr what) pure (checkAnnotations t tenv e)
    checkStmts tenv = mapM_ $ \case
      SPrint e -> checkE tenv "print" e
      SAssign x e -> do
        case Map.lookup x tenv of
          Just (TInt _) -> pure ()
          _ -> Left ("assignment to non-integer " ++ x)
        checkE tenv ("assign " ++ x) e
        case decay (exprType e) of
          TInt _ -> pure ()
          ty -> Left ("assignment of non-integer " ++ show ty)
      SIf c ts es -> do
        checkE tenv "if condition" c
        case decay (exprType c) of
          TInt _ -> pure ()
          ty -> Left ("if condition has non-integer type " ++ show ty)
        checkStmts tenv ts
        checkStmts tenv es
      SFor iv n body -> do
        when (n < 0) (Left ("negative loop count " ++ show n))
        when (Map.member iv tenv) (Left ("loop variable shadows " ++ iv))
        checkStmts (Map.insert iv (TInt KInt) tenv) body

evalStmts :: Target -> TypeEnv -> ValueEnv -> [Stmt] -> Either String (ValueEnv, [Integer])
evalStmts t tenv = go []
  where
    evalE te ve e = either (Left . show) Right (eval t te ve e)
    go acc venv [] = Right (venv, reverse acc)
    go acc venv (s : ss) = case s of
      SPrint e -> do
        v <- evalE tenv venv e
        go (convertTo t KULLong v : acc) venv ss
      SAssign x e -> case Map.lookup x tenv of
        Just (TInt k) -> do
          v <- evalE tenv venv e
          go acc (Map.insert x (convertTo t k v) venv) ss
        _ -> Left ("assignment to non-integer " ++ x)
      SIf c ts es -> do
        vc <- evalE tenv venv c
        (venv', out) <- evalStmts t tenv venv (if vc /= 0 then ts else es)
        go (reverse out ++ acc) venv' ss
      SFor iv n body -> do
        let tenv' = Map.insert iv (TInt KInt) tenv
            step (v0, o0) i = do
              (v1, o1) <- evalStmts t tenv' (Map.insert iv (toInteger i) v0) body
              Right (Map.delete iv v1, reverse o1 ++ o0)
        (venv', acc') <- foldM step (venv, acc) [0 .. n - 1]
        go acc' venv' ss

-- | The printed values (before hex formatting).
expectedLines :: Target -> Program -> Either String [Integer]
expectedLines t (Program vs ss) = do
  venv <- valueEnvOf t vs
  snd <$> evalStmts t (typeEnvOf vs) venv ss

expectedOutput :: Target -> Program -> Either String String
expectedOutput t p = concatMap ((++ "\n") . formatHex) <$> expectedLines t p

formatHex :: Integer -> String
formatHex v = let h = showHex v "" in replicate (16 - length h) '0' ++ h

-- | Locals: one to three of every integer kind, initialized from a constant
-- expression (sometimes out of the kind's range: an implementation-defined
-- conversion that gcc defines as wrapping). Roughly half XOR with a volatile
-- zero so -O2 cannot constant-fold the entire function.
genVars :: Env -> Gen [VarDecl]
genVars env = fmap concat . forM allKinds $ \k -> do
  n <- choose (1, 3)
  forM [0 .. n - 1] $ \i -> do
    let t = envTarget env
    v <- frequency [(6, genValue t k), (1, genValue t KLLong)]
    ini <- initializer t v
    ws <- genSpelling k
    opq <- elements [False, True]
    pure (VarDecl (kindAbbrev k ++ show (i :: Int)) (TypeName ws (TInt k)) (Just ini) opq)
  where
    initializer t v
      | v >= 0 = genKindFor t v >>= \lk -> genLiteralOfValue env lk v
      | otherwise = do
          lk <- genKindFor t (negate v)
          c <- genLiteralOfValue env lk (negate v)
          pure (Expr (TInt (promote t lk)) (Unary Neg c))
    genKindFor t v = elements [k | k <- [KInt, KUInt, KLong, KULong, KLLong, KULLong], inRange t k v]

-- | Repair an expression with level-2 rewrites only (monotone: never
-- introduces new UB on other inputs).
repairExprL2 :: Target -> TypeEnv -> ValueEnv -> Expr -> Either String (Expr, [RepairEvent])
repairExprL2 t tenv venv = go (0 :: Int) []
  where
    go iter evs e
      | iter > 200 = Left "level-2 UB repair did not converge"
      | otherwise = case eval t tenv venv e of
          Right _ -> Right (e, reverse evs)
          Left (Unsupported p msg) -> Left ("interpreter: " ++ msg ++ " at " ++ show p)
          Left (UB p kind) -> case level2 t =<< subexprAt p e of
            Just n' -> go (iter + 1) (RepairEvent 2 kind : evs) (modifyAt p (const n') e)
            Nothing -> Left ("no level-2 repair for " ++ show kind ++ " at " ++ show p)

-- | Execute and repair a statement list using level-2 rewrites.
repairStmtsL2 :: Target -> TypeEnv -> ValueEnv -> [Stmt] -> Either String (ValueEnv, [Stmt], [RepairEvent])
repairStmtsL2 t tenv = go [] []
  where
    go acc evs venv [] = Right (venv, reverse acc, reverse evs)
    go acc evs venv (s : ss) = case s of
      SPrint e -> do
        (e', ev1) <- repairExprL2 t tenv venv e
        go (SPrint e' : acc) (reverse ev1 ++ evs) venv ss
      SAssign x e -> case Map.lookup x tenv of
        Just (TInt k) -> do
          (e', ev1) <- repairExprL2 t tenv venv e
          v <- either (Left . show) Right (eval t tenv venv e')
          go (SAssign x e' : acc) (reverse ev1 ++ evs) (Map.insert x (convertTo t k v) venv) ss
        _ -> Left ("assignment to non-integer " ++ x)
      SIf c ts es -> do
        (c', ev1) <- repairExprL2 t tenv venv c
        vc <- either (Left . show) Right (eval t tenv venv c')
        if vc /= 0
          then do
            (venv', ts', ev2) <- repairStmtsL2 t tenv venv ts
            go (SIf c' ts' es : acc) (reverse ev2 ++ reverse ev1 ++ evs) venv' ss
          else do
            (venv', es', ev2) <- repairStmtsL2 t tenv venv es
            go (SIf c' ts es' : acc) (reverse ev2 ++ reverse ev1 ++ evs) venv' ss
      SFor iv n body -> do
        (venv', body', ev1) <- repairForLoop t tenv venv iv n body
        go (SFor iv n body' : acc) (reverse ev1 ++ evs) venv' ss

-- | Iterate a @for@ loop and escalate any UB hit on any iteration to level 2,
-- restarting from iteration 0 after each change until a full pass is clean.
repairForLoop ::
  Target -> TypeEnv -> ValueEnv -> String -> Int -> [Stmt] -> Either String (ValueEnv, [Stmt], [RepairEvent])
repairForLoop t tenv venv0 iv n = go (0 :: Int) []
  where
    tenv' = Map.insert iv (TInt KInt) tenv
    go iter allEvs body
      | iter > 200 = Left "loop UB repair did not converge"
      | otherwise = do
          (venv', body', passEvs) <- runPass venv0 body [] 0
          if null passEvs
            then Right (venv', body', allEvs)
            else go (iter + 1) (allEvs ++ passEvs) body'
    runPass venv body evs i
      | i >= n = Right (venv, body, evs)
      | otherwise = do
          (venv1, body', ev1) <- repairStmtsL2 t tenv' (Map.insert iv (toInteger i) venv) body
          runPass (Map.delete iv venv1) body' (evs ++ ev1) (i + 1)

-- | A runnable program, already UB-repaired, plus its type-probe twin.
genProgram :: Target -> GenConfig -> Gen (Either String GenResult)
genProgram t cfg = do
  let env0 = Env t cfg [] (cfgMaxDepth cfg)
  vars <- genVars env0
  let assignable = [(vdName v, k) | v <- vars, TInt k <- [tnType (vdTypeName v)]]
      env = env0 {envVars = [(vdName v, tnType (vdTypeName v)) | v <- vars]}
      tenv = typeEnvOf vars
  case valueEnvOf t vars of
    Left err -> pure (Left err)
    Right venv0 -> do
      res <- genBlock env assignable tenv venv0 (0 :: Int) (max 1 (cfgExprs cfg `div` 2))
      case res of
        Left err -> pure (Left err)
        Right (stmts, evs, mutated) -> do
          let finals = [SPrint (Expr (fromMaybe (TInt KInt) (Map.lookup x tenv)) (Var x)) | x <- nub mutated]
              prog = Program vars (stmts ++ finals)
          probe <- genProbeProgram env prog
          pure $ do
            checkProgram t prog
            checkProbeProgram t probe
            unless (null (progStmts prog)) (void (expectedOutput t prog))
            pure (GenResult prog probe evs)
  where
    genChecked eenv te dLo dHi = do
      k <- genKind
      d <- choose (dLo, dHi)
      e <- genExpr eenv {envDepth = d} (TInt k)
      pure (either (\err -> Left ("ill-typed expression: " ++ show err)) (const (Right e)) (checkAnnotations t te e))
    genRepaired eenv te ve =
      genChecked eenv te 2 (max 2 (cfgMaxDepth cfg))
        >>= either (pure . Left) (repairExpr t te ve (cfgSkipToLevel2 cfg))
    genAssign eenv assignable te ve = do
      (x, k) <- elements assignable
      genRepaired eenv te ve >>= \case
        Left err -> pure (Left err)
        Right (e, ev) ->
          pure $ do
            v <- either (Left . show) Right (eval t te ve e)
            Right (Map.insert x (convertTo t k v) ve, SAssign x e, ev, x)
    genRawStmt eenv assignable te =
      let rawE = genChecked eenv te 1 (max 1 (cfgMaxDepth cfg - 1))
       in frequency
            [ (4, do (x, _) <- elements assignable; fmap (SAssign x) <$> rawE)
            , (2, fmap SPrint <$> rawE)
            ,
              ( 2
              , do
                  (x1, _) <- elements assignable
                  (x2, _) <- elements assignable
                  mc <- rawE
                  m1 <- rawE
                  m2 <- rawE
                  pure (SIf <$> mc <*> (pure . SAssign x1 <$> m1) <*> (pure . SAssign x2 <$> m2))
              )
            ]
    genArm eenv assignable te ve0 = go ve0 [] [] []
      where
        go ve acc evs mut 0 = pure (Right (ve, reverse acc, evs, mut))
        go ve acc evs mut k =
          genAssign eenv assignable te ve >>= \case
            Left err -> pure (Left err)
            Right (ve', s, ev, x) -> go ve' (s : acc) (evs ++ ev) (x : mut) (k - 1)
    genBlock eenv assignable te ve0 li0 = go ve0 li0 [] [] []
      where
        go _ _ acc evs mut 0 = pure (Right (reverse acc, evs, mut))
        go ve li acc evs mut remN = do
          choice <- frequency [(4, pure (0 :: Int)), (4, pure 1), (2, pure 2), (2, pure 3)]
          case choice of
            0 ->
              genRepaired eenv te ve >>= \case
                Left err -> pure (Left err)
                Right (e, ev) -> go ve li (SPrint e : acc) (evs ++ ev) mut (remN - 1)
            1 ->
              genAssign eenv assignable te ve >>= \case
                Left err -> pure (Left err)
                Right (ve', s, ev, x) -> go ve' li (s : acc) (evs ++ ev) (x : mut) (remN - 1)
            2 ->
              genRepaired eenv te ve >>= \case
                Left err -> pure (Left err)
                Right (c, evc) -> case eval t te ve c of
                  Left f -> pure (Left (show f))
                  Right vc -> do
                    rt <- choose (1, 3 :: Int) >>= genArm eenv assignable te ve
                    re <- choose (1, 3 :: Int) >>= genArm eenv assignable te ve
                    case (rt, re) of
                      (Right (veT, ts, evT, mT), Right (veE, es, evE, mE)) ->
                        let (ve', m') = if vc /= 0 then (veT, mT) else (veE, mE)
                         in go ve' li (SIf c ts es : acc) (evs ++ evc ++ evT ++ evE) (m' ++ mut) (remN - 1)
                      (Left err, _) -> pure (Left err)
                      (_, Left err) -> pure (Left err)
            _ -> do
              let iv = "k" ++ show li
                  eenv' = eenv {envVars = (iv, TInt KInt) : envVars eenv}
                  te' = Map.insert iv (TInt KInt) te
              n <- choose (2, 5)
              rawRes <- sequence <$> (choose (2, 4) >>= flip replicateM (genRawStmt eenv' assignable te'))
              case rawRes of
                Left err -> pure (Left err)
                Right rawBody -> case repairForLoop t te ve iv n rawBody of
                  Left err -> pure (Left err)
                  Right (ve', body', evL) ->
                    let mL = [x | SAssign x _ <- body'] ++ [x | SIf _ ts es <- body', SAssign x _ <- ts ++ es]
                     in go ve' (li + 1) (SFor iv n body' : acc) (evs ++ evL) (mL ++ mut) (remN - 1)

-- | Probes: every subexpression of the runnable program's (repaired)
-- expressions, plus some unevaluated expressions over pointers and arrays.
genProbeProgram :: Env -> Program -> Gen ProbeProgram
genProbeProgram env prog = do
  let loopVars =
        [ VarDecl iv (typeName (TInt KInt)) (Just (lit (envTarget env) KInt 0)) False
        | iv <- nub (concatMap stmtLoopVars (progStmts prog))
        ]
      ptrVars =
        [ VarDecl "p0" (typeName (TPtr (TInt KInt))) Nothing False
        , VarDecl "p1" (typeName (TPtr (TInt KInt))) Nothing False
        , VarDecl "p2" (typeName (TPtr (TInt KLong))) Nothing False
        , VarDecl "p3" (typeName (TPtr (TInt KUChar))) Nothing False
        , VarDecl "a0" (typeName (TArray (TInt KInt) 3)) Nothing False
        , VarDecl "a1" (typeName (TArray (TInt KLong) 4)) Nothing False
        , VarDecl "a2" (typeName (TArray (TInt KUChar) 5)) Nothing False
        ]
      vars = progVars prog ++ loopVars ++ ptrVars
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
  , "static volatile int opaque_zero = 0;"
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
declDoc (VarDecl x (TypeName ws ty) ini opq) =
  hsep (map pretty ws) <+> pretty (declarator ty x) <> maybe mempty initDoc ini <> ";"
  where
    initDoc e
      | opq = " =" <+> parens (prettyExprAt 1 e) <+> "^ opaque_zero"
      | otherwise = " =" <+> prettyExprAt 1 e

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

stmtDoc :: Stmt -> Doc ann
stmtDoc = \case
  SPrint e ->
    printCall (prettyExprAt 1 (Expr (TInt KULLong) (Cast (typeName (TInt KULLong)) e)))
  SAssign x e ->
    pretty x <+> "=" <+> prettyExprAt 1 e <> ";"
  SIf c ts [] ->
    vsep ["if (" <> prettyExpr c <> ") {", indent 4 (vsep (map stmtDoc ts)), "}"]
  SIf c ts es ->
    vsep
      [ "if (" <> prettyExpr c <> ") {"
      , indent 4 (vsep (map stmtDoc ts))
      , "} else {"
      , indent 4 (vsep (map stmtDoc es))
      , "}"
      ]
  SFor iv n body ->
    vsep
      [ "for (int "
          <> pretty iv
          <> " = 0; "
          <> pretty iv
          <> " < "
          <> pretty n
          <> "; "
          <> pretty iv
          <> " = "
          <> pretty iv
          <> " + 1) {"
      , indent 4 (vsep (map stmtDoc body))
      , "}"
      ]

renderProgram :: Program -> String
renderProgram (Program vs ss) =
  renderDoc (vsep (prelude ++ [mainDoc vs (map stmtDoc ss)]) <> line)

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
