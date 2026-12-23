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
  , FuncDef (..)
  , Program (..)
  , ProbeProgram (..)
  , GenResult (..)
  , progExprs
  , allProgExprs
  , stmtExprs
  , stmtVars
  , stmtLoopVars
  , funcMapOf
  , funcEnvOf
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

import Control.Monad (foldM, foldM_, forM, forM_, replicateM, unless, void, when)
import Data.List (findIndex, nub, sort, sortBy)
import Data.Map.Strict qualified as Map
import Data.Maybe (fromMaybe)
import Data.Set qualified as Set
import FuzzGen.Build (binary, castExpr, constExpr, lit)
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Gen
import FuzzGen.Interp
import FuzzGen.PrettyC
import FuzzGen.Repair
import FuzzGen.TypeCheck
import Numeric (showHex)
import Prettyprinter
import Test.QuickCheck (Gen, choose, elements, frequency, shuffle)
import Test.QuickCheck.Gen (unGen)
import Test.QuickCheck.Random (mkQCGen)

data Program = Program
  { progFuncs :: [FuncDef]
  , progGlobals :: [VarDecl]
  , progVars :: [VarDecl]
  , progStmts :: [Stmt]
  }
  deriving (Eq, Show)

progExprs :: Program -> [Expr]
progExprs p =
  concatMap stmtExprs (progStmts p)
    ++ [e | v <- progGlobals p ++ progVars p, Just e <- [vdInit v]]

allProgExprs :: Program -> [Expr]
allProgExprs p =
  progExprs p ++ concat [fnReturn f : concatMap stmtExprs (fnBody f) | f <- progFuncs p]

-- | Each probe prints the index of its static type in 'probeTypes'.
data ProbeProgram = ProbeProgram
  { probeFuncs :: [FuncDef]
  , probeGlobals :: [VarDecl]
  , probeVars :: [VarDecl]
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

funcMapOf :: [FuncDef] -> FuncMap
funcMapOf fs = Map.fromList [(fnName f, f) | f <- fs]

funcEnvOf :: [FuncDef] -> FuncEnv
funcEnvOf fs = go Map.empty fs
  where
    -- Each signature's write set is the function's own global writes
    -- plus, transitively, its callees' (helpers form a DAG in list order).
    go env [] = env
    go env (f : rest) =
      let called = nub (concatMap stmtCalls (fnBody f) ++ callsOf (fnReturn f))
          indirectWrites =
            [w | s <- fnBody f ++ [SPrint (fnReturn f)], (_, Expr _ (IndirectCall _ _)) <- universeOfStmt s, (_, sig) <- Map.toList env, w <- fsWrites sig]
          writes = nub (ownGlobalWrites f ++ concatMap (\c -> maybe [] fsWrites (Map.lookup c env)) called ++ indirectWrites)
       in go (Map.insert (fnName f) ((funcSig f) {fsWrites = writes}) env) rest
    universeOfStmt s = concatMap universe (stmtExprs s)

typeEnvOf :: [VarDecl] -> TypeEnv
typeEnvOf vs = Map.fromList [(vdName v, tnType (vdTypeName v)) | v <- vs]

-- | The type checker over a whole program: every helper function (in DAG
-- order, so no recursion), every annotation, every type name, every
-- initializer, and every statement.
checkProgram :: Target -> Program -> Either String ()
checkProgram t (Program fs gs vs ss) = do
  fenv <- foldM (checkFunc (typeEnvOf gs)) Map.empty fs
  checkVars fenv "global" Map.empty gs
  checkVars fenv "main" (typeEnvOf gs) vs
  when (any (`elem` map vdName gs) (map vdName vs)) (Left "global/local name collision")
  checkStmts fenv True (Map.union (typeEnvOf vs) (typeEnvOf gs)) False False True [] ss
  where
    reserved = ["main", "print_hex", "putchar", "opaque_zero"]
    showErr what (TypeError p m) = what ++ " at " ++ show p ++ ": " ++ m
    checkE fenv tenv what e = do
      either (Left . showErr what) pure (checkAnnotationsWith t fenv tenv e)
      either (\m -> Left (what ++ ": " ++ m)) (const (Right ())) (checkSequencing e)
    checkVars vfenv scope base decls = do
      let names = map vdName decls
      when (length (nub names) /= length names) (Left (scope ++ ": duplicate local name"))
      foldM_
        ( \tenv (VarDecl x tn ini _) -> do
            either (\m -> Left (scope ++ "/" ++ x ++ ": " ++ m)) pure (checkTypeName tn)
            forM_ ini $ \e -> do
              checkE vfenv tenv (scope ++ " initializer of " ++ x) e
              when (hasSideEffect e) (Left (scope ++ " initializer of " ++ x ++ " has side effect"))
              case (tnType tn, decay (exprType e)) of
                (TInt _, TInt _) -> pure ()
                (TPtr pty, TPtr ety) | pty == ety -> pure ()
                (ty, _) | exprType e == ty -> pure ()
                (ty, ety) -> Left (scope ++ " initializer of " ++ x ++ ": " ++ show ety ++ " for " ++ show ty)
            pure (Map.insert x (tnType tn) tenv)
        )
        base
        decls
    checkFunc gtenv fenv fn = do
      let name = fnName fn
      when (name `elem` reserved) (Left ("reserved function name " ++ name))
      when (Map.member name fenv) (Left ("duplicate function " ++ name))
      either (\m -> Left (name ++ " return type: " ++ m)) pure (checkTypeName (fnRet fn))
      case tnType (fnRet fn) of
        TInt _ -> pure ()
        TStruct _ -> pure ()
        TUnion _ -> pure ()
        ty -> Left (name ++ ": unsupported return type " ++ show ty)
      let pnames = map fst (fnParams fn)
      when (length (nub pnames) /= length pnames) (Left (name ++ ": duplicate parameter name"))
      forM_ (fnParams fn) $ \(p, tn) -> do
        either (\m -> Left (name ++ "/" ++ p ++ ": " ++ m)) pure (checkTypeName tn)
        case tnType tn of
          TInt _ -> pure ()
          TPtr (TInt _) -> pure ()
          TPtr (TStruct _) -> pure ()
          TPtr (TUnion _) -> pure ()
          TStruct _ -> pure ()
          TUnion _ -> pure ()
          ty -> Left (name ++ "/" ++ p ++ ": unsupported parameter " ++ show ty)
      checkVars fenv name (Map.fromList [(p, tnType tn) | (p, tn) <- fnParams fn] `Map.union` gtenv) (fnVars fn)
      when (any ((`elem` pnames) . vdName) (fnVars fn)) (Left (name ++ ": local shadows parameter"))
      let tenv = (Map.fromList [(p, tnType tn) | (p, tn) <- fnParams fn] `Map.union` typeEnvOf (fnVars fn)) `Map.union` gtenv
      checkStmts fenv False tenv False False True [] (fnBody fn)
      checkE fenv tenv (name ++ " return") (fnReturn fn)
      case (tnType (fnRet fn), decay (exprType (fnReturn fn))) of
        (TInt _, TInt _) -> pure ()
        (sty, sty2) | isStructUnion sty && sty == sty2 -> pure ()
        (rty, ty) -> Left (name ++ ": return of " ++ show ty ++ " for return type " ++ show rty)
      pure (Map.insert name (funcSig fn) fenv)
    checkStmts fenv allowPrint tenv inLoop inSwitch isTop topLabels ss = do
      let labels = if isTop then [l | SLabel l _ <- ss] else topLabels
      when (isTop && length (nub labels) /= length labels) (Left "duplicate label")
      mapM_ (checkStmt isTop labels) ss
      where
        checkStmt stmtTop labels = \case
          SPrint e -> do
            unless allowPrint (Left "SPrint inside helper function")
            checkE fenv tenv "print" e
          SAssign x e -> do
            case Map.lookup x tenv of
              Just (TInt _) -> pure ()
              _ -> Left ("assignment to non-integer " ++ x)
            checkE fenv tenv ("assign " ++ x) e
            (_, we, _) <- checkSequencing e
            when (Set.member x we) (Left ("unsequenced modification of " ++ x ++ " in rhs of assignment"))
            case decay (exprType e) of
              TInt _ -> pure ()
              ty -> Left ("assignment of non-integer " ++ show ty)
          SIndexAssign a dims idxs e -> do
            case Map.lookup a tenv of
              Just ty | arrayDims ty == dims && not (null dims) && length idxs == length dims -> pure ()
              _ -> Left ("indexed assignment to non-array " ++ a)
            forM_ idxs $ \idx -> do
              checkE fenv tenv ("index of " ++ a) idx
              case decay (exprType idx) of
                TInt _ -> pure ()
                ti -> Left ("indexed assignment index type error: " ++ show ti)
            checkE fenv tenv ("assign " ++ a ++ "[...]") e
            rws <- mapM checkSequencing idxs
            let (ri, wi, rmi) = (Set.unions [r | (r, _, _) <- rws], Set.unions [w | (_, w, _) <- rws], any (\(_, _, rm) -> rm) rws)
            (_, we, _) <- checkSequencing e
            unless (Set.null wi) (Left ("side effect in index of " ++ a))
            unless (Set.disjoint ri we) (Left ("unsequenced modification of index var in " ++ a ++ "[idx] = rhs"))
            when (rmi && not (Set.null we)) (Left ("unsequenced deref in index with side effect in rhs of " ++ a))
            case decay (exprType e) of
              TInt _ -> pure ()
              te' -> Left ("indexed assignment type error: " ++ show te')
          SDerefAssign p e -> do
            case Map.lookup p tenv of
              Just (TPtr (TInt _)) -> pure ()
              _ -> Left ("dereference assignment through non-pointer " ++ p)
            checkE fenv tenv ("deref assign *" ++ p) e
            (_, we, _) <- checkSequencing e
            unless (Set.null we) (Left ("side effect in rhs of *" ++ p ++ " = rhs"))
            case decay (exprType e) of
              TInt _ -> pure ()
              ty -> Left ("dereference assignment of non-integer " ++ show ty)
          SPtrAssign p pe -> do
            pty <- case Map.lookup p tenv of
              Just (TPtr ty) -> Right ty
              _ -> Left ("pointer assignment to non-pointer " ++ p)
            checkE fenv tenv ("ptr assign " ++ p) pe
            (_, we, _) <- checkSequencing pe
            unless (Set.null we) (Left ("side effect in rhs of pointer assign " ++ p))
            case decay (exprType pe) of
              TPtr ty | ty == pty -> pure ()
              ty -> Left ("pointer assignment type mismatch for " ++ p ++ ": " ++ show ty)
          SLvalueAssign lhs rhs -> do
            checkE fenv tenv "lvalue assign lhs" lhs
            checkE fenv tenv "lvalue assign rhs" rhs
            case exprNode lhs of
              Var _ -> pure ()
              Index _ _ _ -> pure ()
              Member _ _ -> pure ()
              Deref _ -> pure ()
              _ -> Left "lvalue assign lhs is not an lvalue"
            case (exprType lhs, decay (exprType rhs)) of
              (TInt _, TInt _) -> pure ()
              (sty, sty2) | isStructUnion sty && sty == sty2 -> pure ()
              (fty@(TFunPtr _ _), fty2) | fty == fty2 -> pure ()
              (lt, rt) -> Left ("lvalue assignment type error: " ++ show lt ++ " = " ++ show rt)
            (rl, wl, _) <- checkSequencing lhs
            (_, wr, _) <- checkSequencing rhs
            unless (Set.null wl) (Left "side effect in lvalue assign lhs")
            unless (Set.disjoint rl wr) (Left "unsequenced modification in lvalue assign")
          SIf c ts es -> do
            checkE fenv tenv "if condition" c
            case decay (exprType c) of
              TInt _ -> pure ()
              ty -> Left ("if condition has non-integer type " ++ show ty)
            checkStmts fenv allowPrint tenv inLoop inSwitch False labels ts
            checkStmts fenv allowPrint tenv inLoop inSwitch False labels es
          SFor iv n body -> do
            when (n < 0) (Left ("negative loop count " ++ show n))
            when (Map.member iv tenv) (Left ("loop variable shadows " ++ iv))
            when (iv `elem` concatMap stmtWrites body) (Left ("loop variable " ++ iv ++ " modified in loop body"))
            checkStmts fenv allowPrint (Map.insert iv (TInt KInt) tenv) True False False labels body
          SSwitch c cases def -> do
            checkE fenv tenv "switch condition" c
            pk <- case decay (exprType c) of
              TInt ck -> Right (promote t ck)
              ty -> Left ("switch condition has non-integer type " ++ show ty)
            let vals = [constValueOf t lab | (lab, _) <- cases]
            when (any isNothing' vals) (Left "case label is not a constant")
            let vs = [v | Just v <- vals]
            when (any (not . inRange t pk) vs) (Left "case value out of range of promoted type")
            when (length (nub (map (convertTo t pk) vs)) /= length vs) (Left "duplicate case value")
            forM_ cases $ \(_, body) -> checkStmts fenv allowPrint tenv inLoop True False labels body
            checkStmts fenv allowPrint tenv inLoop True False labels def
          SWhile c body -> do
            checkCond "while" c
            checkStmts fenv allowPrint tenv True False False labels body
          SDoWhile body c -> do
            checkStmts fenv allowPrint tenv True False False labels body
            checkCond "do-while" c
          SBreak -> unless (inLoop || inSwitch) (Left "break outside loop or switch")
          SContinue -> unless inLoop (Left "continue outside loop")
          SGoto lab -> unless (lab `elem` labels) (Left ("goto to unknown label " ++ lab))
          SLabel _ s -> do
            unless stmtTop (Left "label not at top level")
            checkStmt False labels s
        checkCond what c = do
          checkE fenv tenv (what ++ " condition") c
          case decay (exprType c) of
            TInt _ -> pure ()
            ty -> Left (what ++ " condition has non-integer type " ++ show ty)
        isNothing' = \case
          Nothing -> True
          Just _ -> False

-- | The printed values (before hex formatting).
expectedLines :: Target -> Program -> Either String [Integer]
expectedLines t (Program fs gs vs ss) = do
  gmem <- memEnvOfGlobals t gs
  (_, mem) <- memEnvOfWith t (typeEnvOf gs) gmem vs
  snd <$> evalStmtsWith t (funcMapOf fs) (Map.union (typeEnvOf vs) (typeEnvOf gs)) mem ss

expectedOutput :: Target -> Program -> Either String String
expectedOutput t p = concatMap ((++ "\n") . formatHex) <$> expectedLines t p

formatHex :: Integer -> String
formatHex v = let h = showHex v "" in replicate (16 - length h) '0' ++ h

genInitializer :: Env -> Integer -> Gen Expr
genInitializer env v
  | v >= 0 = genKindFor v >>= \lk -> genLiteralOfValue env lk v
  | otherwise = do
      lk <- genKindFor (negate v)
      c <- genLiteralOfValue env lk (negate v)
      pure (Expr (TInt (promote t lk)) (Unary Neg c))
  where
    t = envTarget env
    genKindFor x = elements [k | k <- [KInt, KUInt, KLong, KULong, KLLong, KULLong], inRange t k x]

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
    ini <- genInitializer env v
    ws <- genSpelling k
    opq <- elements [False, True]
    pure (VarDecl (kindAbbrev k ++ show (i :: Int)) (TypeName ws (TInt k)) (Just ini) opq)

narrowKinds :: [IntKind]
narrowKinds = [KBool, KChar, KSChar, KUChar, KShort, KUShort]

-- | Generate a DAG of 4 to 6 static helper functions: small inline-able
-- helpers, wide helpers with >6 parameters (stack arguments), and larger
-- non-inlined helpers with branches, loops, opaque locals and nested calls.
genFuncs :: Env -> Gen (Either String [FuncDef])
genFuncs env0 = do
  nFuncs <- choose (4, 6 :: Int)
  go (0 :: Int) [] nFuncs
  where
    t = envTarget env0
    go i acc total
      | i >= total = pure (Right (reverse acc))
      | otherwise = do
          r <- genOneFunc i (reverse acc)
          case r of
            Left err -> pure (Left err)
            Right fn -> go (i + 1) (fn : acc) total
    genOneFunc i earlier = do
      let fname = "f" ++ show i
          isWide = i == 1 || i == 3
          isLarge = i == 2 || i == 3
      nParams <-
        if isWide
          then choose (7, 10 :: Int)
          else
            if i == 0
              then choose (1, 4)
              else frequency [(1, pure 0), (5, choose (2, 6)), (2, choose (7, 9))]
      retKind <-
        if i == 0
          then elements narrowKinds
          else frequency [(1, elements narrowKinds), (1, elements allKinds)]
      retWs <- genSpelling retKind
      nPtrParams0 <-
        if i == 0
          then frequency [(3, pure 0), (1, pure 1)]
          else frequency [(2, pure 0), (2, pure 1), (1, pure 2)]
      let nPtrParams = min nPtrParams0 nParams
      params0 <- forM [0 .. nParams - 1] $ \j -> do
        pk <- elements allKinds
        ws <- genSpelling pk
        let ty = if j >= nParams - nPtrParams then TPtr (TInt pk) else TInt pk
        pure (fname ++ "p" ++ show j, TypeName ws ty)
      -- Sometimes a by-value struct parameter, and/or convert the last
      -- pointer parameter to a struct pointer.
      styP <- genStructType 1
      useStructVal <- frequency [(3, pure False), (1, pure True)]
      useStructPtr <- frequency [(3, pure False), (1, pure True)]
      let params1 = if useStructVal then params0 ++ [(fname ++ "sv", typeName styP)] else params0
          ptrIdxs = [j | (j, (_, tn)) <- zip [0 ..] params1, TPtr _ <- [tnType tn]]
          params =
            if useStructPtr && not (null ptrIdxs)
              then [if j == last ptrIdxs then (nm, typeName (TPtr styP)) else (nm, tn) | (j, (nm, tn)) <- zip [0 ..] params1]
              else params1
      styS <- genStructType 1
      hasStructLocal <- frequency [(2, pure False), (1, pure True)]
      retStruct <- if i == 0 then pure False else frequency [(4, pure False), (1, pure True)]
      styR <- genStructType 1
      nLocals <- if isLarge then choose (2, 4 :: Int) else choose (0, 2)
      locals <- forM [0 .. nLocals - 1] $ \j -> do
        lk <- elements allKinds
        v <- frequency [(6, genValue t lk), (1, genValue t KLLong)]
        ini <- genInitializer env0 v
        ws <- genSpelling lk
        opq <- elements (if isLarge then [True, True, False] else [False, True])
        pure (VarDecl (fname ++ "l" ++ show j) (TypeName ws (TInt lk)) (Just ini) opq)
      hasArr <- frequency [(2, pure False), (1, pure True)]
      (arrDecls, arrInitStmts, arrInfo) <-
        if not hasArr
          then pure ([], [], Nothing)
          else do
            ek <- frequency [(1, elements narrowKinds), (1, elements allKinds)]
            dims <- genDims
            ws <- genSpelling ek
            let aname = fname ++ "a0"
                decl = VarDecl aname (TypeName ws (mkArrayType ek dims)) Nothing False
            inits <- forM (litIndices t dims) $ \idxs -> do
              v <- frequency [(6, genValue t ek), (1, genValue t KLLong)]
              ie <- genInitializer env0 v
              pure (SIndexAssign aname dims idxs ie)
            pure ([decl], inits, Just (aname, ek, dims))
      let scalarLocals = [(vdName v, k) | v <- locals, TInt k <- [tnType (vdTypeName v)]]
      hasPtrLocal <- frequency [(2, pure False), (1, pure True)]
      ptrLocalDecls <-
        if not hasPtrLocal
          then pure []
          else do
            let targets =
                  [(x, ek, Expr (TPtr (TInt ek)) (AddrOf (Expr (TInt ek) (Var x)))) | (x, ek) <- scalarLocals]
                    ++ [(an, ek, Expr (TArray (TInt ek) n) (Var an)) | Just (an, ek, [n]) <- [arrInfo]]
            if null targets
              then pure []
              else do
                (_, ek, ini) <- elements targets
                ws <- genSpelling ek
                pure [VarDecl (fname ++ "pt0") (TypeName ws (TPtr (TInt ek))) (Just ini) False]
      (structDecls, structInitStmts) <-
        if not hasStructLocal && not retStruct
          then pure ([], [])
          else do
            let sty = if retStruct then styR else styS
                nm = fname ++ "st0"
                decl = VarDecl nm (typeName sty) Nothing False
            inits <- fieldInitStmts env0 (Expr sty (Var nm)) sty
            pure ([decl], inits)
      let allLocals = locals ++ arrDecls ++ ptrLocalDecls ++ structDecls
          fenvList = Map.toList (funcEnvOf earlier)
          fenv = funcEnvOf earlier
          varList = [(p, tnType tn) | (p, tn) <- params] ++ [(vdName v, tnType (vdTypeName v)) | v <- allLocals] ++ envVars env0
          assignable = [(x, k) | (x, TInt k) <- varList]
          ptrListFn = [(x, k) | (x, TPtr (TInt k)) <- varList]
          tenv = Map.fromList varList
          callBudget = if i < 2 || null earlier then 0 else 1
          fenvGen =
            env0
              { envConfig = (envConfig env0) {cfgPointers = True}
              , envVars = varList
              , envMutable = assignable
              , envAllowEffects = True
              , envAllowDeref = True
              , envFuncs = fenvList
              , envAllFuncs = fenvList
              , envCallBudget = callBudget
              }
      nStmts <-
        if null assignable && null ptrListFn
          then pure 0
          else if isLarge then choose (4, 6) else choose (1, 2)
      mBody <- genFuncStmts t fname fenvGen fenv assignable ptrListFn tenv isLarge nStmts
      retExprKind <- frequency [(1, pure retKind), (1, genKind)]
      retDepth <- choose (1, if isLarge then 3 else 2)
      retExpr <-
        if retStruct
          then pure (Expr styR (Var (fname ++ "st0")))
          else genExpr fenvGen {envDepth = retDepth, envAllowEffects = False} (TInt retExprKind)
      let retTyName = if retStruct then typeName styR else TypeName retWs (TInt retKind)
      pure $ do
        body <- mBody
        either (\err -> Left (fname ++ " return: " ++ show err)) pure (checkAnnotationsWith t fenv tenv retExpr)
        Right (FuncDef fname retTyName params allLocals (arrInitStmts ++ structInitStmts ++ body) retExpr)

genFuncStmts ::
  Target ->
  String ->
  Env ->
  FuncEnv ->
  [(String, IntKind)] ->
  [(String, IntKind)] ->
  TypeEnv ->
  Bool ->
  Int ->
  Gen (Either String [Stmt])
genFuncStmts t prefix env fenv assignable ptrList tenv allowLoop = go (0 :: Int) []
  where
    rawE eenv te dLo dHi = do
      k <- genKind
      d <- choose (dLo, dHi)
      e <- genExpr eenv {envDepth = d} (TInt k)
      pure (either (\err -> Left ("func expr: " ++ show err)) (const (Right e)) (checkAnnotationsWith t fenv te e))
    genSimple eenv te = do
      useDeref <-
        if null assignable
          then pure True
          else frequency [(if null ptrList then 0 else 2, pure True), (3, pure False)]
      if useDeref
        then do
          let mcands = [(Expr (TInt fk) (Member base f), fk) | (base, bty) <- memberBases eenv, (f, fty) <- fieldsOf (pointeeOf bty), Just fk <- [fieldValueKind t fty]]
          useMember <- frequency [(if null mcands then 0 else 1, pure True), (1, pure False)]
          if useMember && not (null mcands)
            then do
              (lhs, _) <- elements mcands
              fmap (SLvalueAssign lhs)
                <$> rawE ((withoutPtrCalls eenv) {envAllowEffects = False}) te 1 (min 2 (cfgMaxDepth (envConfig env)))
            else do
              (p, _) <- elements ptrList
              fmap (SDerefAssign p)
                <$> rawE ((withoutPtrCalls eenv) {envAllowEffects = False}) te 1 (min 2 (cfgMaxDepth (envConfig env)))
        else do
          (x, _) <- elements assignable
          let eenv' = (withoutPtrCalls eenv) {envMutable = filter ((/= x) . fst) (envMutable eenv), envVars = filter ((/= x) . fst) (envVars eenv), envNoIndirectWrites = [x]}
          fmap (SAssign x) <$> rawE eenv' te 1 (min 2 (cfgMaxDepth (envConfig env)))
    genIf eenv te = do
      mc <- rawE eenv {envAllowEffects = False} te 1 2
      nt <- choose (1, 2)
      ne <- choose (1, 2)
      ts <- sequence <$> replicateM nt (genSimple eenv te)
      es <- sequence <$> replicateM ne (genSimple eenv te)
      pure (SIf <$> mc <*> ts <*> es)
    go _ acc 0 = pure (Right (reverse acc))
    go li acc remN = do
      choice <-
        frequency
          [ (5, pure (0 :: Int))
          , (2, pure 1)
          , (if allowLoop && li == 0 then 3 else 0, pure 2)
          ]
      case choice of
        0 ->
          genSimple env tenv >>= \case
            Left err -> pure (Left err)
            Right s -> go li (s : acc) (remN - 1)
        1 ->
          genIf env tenv >>= \case
            Left err -> pure (Left err)
            Right s -> go li (s : acc) (remN - 1)
        _ -> do
          let iv = prefix ++ "k" ++ show li
              env' = env {envVars = (iv, TInt KInt) : envVars env}
              te' = Map.insert iv (TInt KInt) tenv
          n <- choose (2, 4)
          k <- choose (2, 3)
          rawBody <- sequence <$> replicateM k (frequency [(3, genSimple env' te'), (1, genIf env' te')])
          -- Optional conditional break/continue at the body end (the
          -- for-loop increment is implicit, so termination is preserved).
          useBc <- elements [0, 1, 2 :: Int]
          mbc <-
            if useBc == 0
              then pure (Right [])
              else fmap (\c -> [SIf c [if useBc == 1 then SBreak else SContinue] []]) <$> rawE env' te' 1 2
          case (rawBody, mbc) of
            (Left err, _) -> pure (Left err)
            (_, Left err) -> pure (Left err)
            (Right body, Right bcStmts) -> go (li + 1) (SFor iv n (body ++ bcStmts) : acc) (remN - 1)

-- | Repair an expression with level-2 rewrites only (monotone: never
-- introduces new UB on other inputs), also repairing any helper function
-- nodes that commit UB via level-2 rewrites.
repairExprL2 ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  Expr ->
  Either String (Expr, FuncMap, [RepairEvent])
repairExprL2 t fenv0 tenv venv = go (0 :: Int) [] fenv0
  where
    go iter evs fenv e
      | iter > 300 = Left "level-2 UB repair did not converge"
      | otherwise = case evalValStateWith t fenv tenv venv e of
          Right _ -> Right (e, fenv, reverse evs)
          Left (Unsupported p msg) -> Left ("interpreter: " ++ msg ++ " at " ++ show p)
          Left (UBInFunc fname loc p kind) -> case repairFuncNode t fenv fname loc p kind of
            Right fenv' -> go (iter + 1) (RepairEvent 2 kind : evs) fenv' e
            Left err -> Left err
          Left (UB p kind) -> case level2 t =<< subexprAt p e of
            Just n' -> go (iter + 1) (RepairEvent 2 kind : evs) fenv (modifyAt p (const n') e)
            Nothing -> Left ("no level-2 repair for " ++ show kind ++ " at " ++ show p)

repairIndex ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  Integer ->
  Expr ->
  Either String (Expr, FuncMap, [RepairEvent])
repairIndex t fenv tenv mem len idx = do
  (idx1, fenv1, ev1) <- repairExprL2 t fenv tenv mem idx
  (iv, _, _) <- either (Left . show) Right (evalStateWith t fenv1 tenv mem idx1)
  if iv >= 0 && iv < len
    then Right (idx1, fenv1, ev1)
    else Right (wrapIndexSafe t len idx1, fenv1, ev1 ++ [RepairEvent 2 IndexOutOfBounds])

-- | Execute and repair a statement list using level-2 rewrites.
repairStmtsL2 ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  [Stmt] ->
  Either String (FuncMap, MemEnv, [Stmt], [RepairEvent])
repairStmtsL2 t fenv0 tenv mem0 ss0 = do
  (fenv, mem', ss', evs, _) <- repairStmtsL2C t fenv0 tenv mem0 ss0
  pure (fenv, mem', ss', evs)

-- | Like 'repairStmtsL2', also reporting how the list's execution ended:
-- a break/continue at this level stops the repair (and the fiction of
-- sequential execution) there, leaving the rest original.
repairStmtsL2C ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  [Stmt] ->
  Either String (FuncMap, MemEnv, [Stmt], [RepairEvent], Control)
repairStmtsL2C t fenv0 tenv mem0 ss0 = goIdx 0 fenv0 mem0 Map.empty [] 0
  where
    finish fenv mem done evs ctrl =
      Right (fenv, mem, [Map.findWithDefault s i done | (i, s) <- zip [0 ..] ss0], reverse evs, ctrl)
    goIdx pc fenv mem done evs steps
      | pc >= length ss0 = finish fenv mem done evs CNormal
      | steps > 100000 = Left "repair step limit exceeded"
      | otherwise = case ss0 !! pc of
          SGoto lab -> case findIndex (labelIs lab) ss0 of
            Just j -> goIdx j fenv mem done evs (steps + 1)
            Nothing -> finish fenv mem (Map.insert pc (SGoto lab) done) evs (CGoto lab)
          SBreak -> finish fenv mem (Map.insert pc SBreak done) evs CBreak
          SContinue -> finish fenv mem (Map.insert pc SContinue done) evs CContinue
          SLabel lab s0 -> do
            let s = case Map.lookup pc done of
                  Just (SLabel _ cur) -> cur
                  _ -> s0
            (fenv1, mem1, ss', ev1, ctrl) <- repairStmtsL2C t fenv tenv mem [s]
            let s' = case ss' of
                  (x : _) -> x
                  [] -> s
                done' = Map.insert pc (SLabel lab s') done
                evs' = reverse ev1 ++ evs
            case ctrl of
              CNormal -> goIdx (pc + 1) fenv1 mem1 done' evs' (steps + 1)
              CGoto lab -> case findIndex (labelIs lab) ss0 of
                Just j -> goIdx j fenv1 mem1 done' evs' (steps + 1)
                Nothing -> finish fenv1 mem1 done' evs' (CGoto lab)
              other -> finish fenv1 mem1 done' evs' other
          s -> case Map.lookup pc done of
            Just s' -> do
              -- Re-repair on each visit: a backward goto reaches this
              -- statement with different values than its first repair saw.
              -- (Level-2 forms are unconditionally safe, so the latest
              -- repaired version is safe for earlier visits too.)
              (fenv1, mem1, s'', ev1, ctrl) <- repairOne fenv mem s'
              let done' = Map.insert pc s'' done
                  evs' = reverse ev1 ++ evs
              case ctrl of
                CNormal -> goIdx (pc + 1) fenv1 mem1 done' evs' (steps + 1)
                CGoto lab -> case findIndex (labelIs lab) ss0 of
                  Just j -> goIdx j fenv1 mem1 done' evs' (steps + 1)
                  Nothing -> finish fenv1 mem1 done' evs' (CGoto lab)
                other -> finish fenv1 mem1 done' evs' other
            Nothing -> do
              (fenv1, mem1, s', ev1, ctrl) <- repairOne fenv mem s
              let done' = Map.insert pc s' done
                  evs' = reverse ev1 ++ evs
              case ctrl of
                CNormal -> goIdx (pc + 1) fenv1 mem1 done' evs' (steps + 1)
                CGoto lab -> case findIndex (labelIs lab) ss0 of
                  Just j -> goIdx j fenv1 mem1 done' evs' (steps + 1)
                  Nothing -> finish fenv1 mem1 done' evs' (CGoto lab)
                other -> finish fenv1 mem1 done' evs' other
    labelIs lab = \case
      SLabel l _ -> l == lab
      _ -> False
    repairOne fenv mem = \case
      SPrint e -> do
        (e', fenv', ev1) <- repairExprL2 t fenv tenv mem e
        (_, _, mem1) <- either (Left . show) Right (evalStateWith t fenv' tenv mem e')
        Right (fenv', mem1, SPrint e', ev1, CNormal)
      SAssign x e -> case Map.lookup x tenv of
        Just (TInt k) -> do
          (e', fenv', ev1) <- repairExprL2 t fenv tenv mem e
          (v, _, mem1) <- either (Left . show) Right (evalStateWith t fenv' tenv mem e')
          Right (fenv', Map.insert x (MVInt (convertTo t k v)) mem1, SAssign x e', ev1, CNormal)
        _ -> Left ("assignment to non-integer " ++ x)
      SIndexAssign a dims idxs e -> case Map.lookup a tenv of
        Just ty
          | arrayDims ty == dims
          , Just k <- baseKindOfC ty -> do
              (fenv1, mem1, ivIdxs, ev1) <-
                foldM
                  ( \(fm, m, accIdx, evsIdx) (d, idx) -> do
                      (idx', fm', ev') <- repairIndex t fm tenv m d idx
                      (iv, _, m') <- either (Left . show) Right (evalStateWith t fm' tenv m idx')
                      Right (fm', m', accIdx ++ [(iv, idx')], evsIdx ++ ev')
                  )
                  (fenv, mem, [], [])
                  (zip dims idxs)
              (e', fenv2, ev2) <- repairExprL2 t fenv1 tenv mem1 e
              (v, _, mem2) <- either (Left . show) Right (evalStateWith t fenv2 tenv mem1 e')
              let flat = sum [iv * product (drop (j + 1) dims) | (j, iv) <- zip [0 ..] (map fst ivIdxs)]
                  elems = case Map.lookup a mem2 of
                    Just (MVArr es _) -> es
                    _ -> Map.empty
                  mem3 = Map.insert a (MVArr (Map.insert flat (convertTo t k v) elems) (arrayTotal ty)) mem2
              Right (fenv2, mem3, SIndexAssign a dims (map snd ivIdxs) e', ev1 ++ ev2, CNormal)
        _ -> Left ("indexed assignment to non-array " ++ a)
      SDerefAssign p e -> do
        (e', fenv', ev1) <- repairExprL2 t fenv tenv mem e
        (mem1, _) <- evalStmtsWith t fenv' tenv mem [SDerefAssign p e']
        Right (fenv', mem1, SDerefAssign p e', ev1, CNormal)
      SPtrAssign p pe -> do
        (mem1, _) <- evalStmtsWith t fenv tenv mem [SPtrAssign p pe]
        Right (fenv, mem1, SPtrAssign p pe, [], CNormal)
      SLvalueAssign lhs rhs -> do
        (lhs', fenv1, mem1, ev1) <- case exprNode lhs of
          Index base dims idxs -> do
            (fm, m, accIdx, evsIdx) <-
              foldM
                ( \(fm', m', acc, evs') (d, idx) -> do
                    (idx', fm'', ev') <- repairIndex t fm' tenv m' d idx
                    (iv, _, m'') <- either (Left . show) Right (evalStateWith t fm'' tenv m' idx')
                    Right (fm'', m'', acc ++ [(iv, idx')], evs' ++ ev')
                )
                (fenv, mem, [], [])
                (zip dims idxs)
            pure (Expr (exprType lhs) (Index base dims (map snd accIdx)), fm, m, evsIdx)
          _ -> pure (lhs, fenv, mem, [])
        (rhs', fenv2, ev2) <- repairExprL2 t fenv1 tenv mem1 rhs
        (mem2, _) <- evalStmtsWith t fenv2 tenv mem1 [SLvalueAssign lhs' rhs']
        Right (fenv2, mem2, SLvalueAssign lhs' rhs', ev1 ++ ev2, CNormal)
      SIf c ts es -> do
        (c', fenv1, ev1) <- repairExprL2 t fenv tenv mem c
        (vc, _, mem1) <- either (Left . show) Right (evalStateWith t fenv1 tenv mem c')
        if vc /= 0
          then do
            (fenv2, mem', ts', ev2, ctrl) <- repairStmtsL2C t fenv1 tenv mem1 ts
            Right (fenv2, mem', SIf c' ts' es, ev1 ++ ev2, ctrl)
          else do
            (fenv2, mem', es', ev2, ctrl) <- repairStmtsL2C t fenv1 tenv mem1 es
            Right (fenv2, mem', SIf c' ts es', ev1 ++ ev2, ctrl)
      SFor iv n body -> do
        (fenv', mem', body', ev1) <- repairForLoop t fenv tenv mem iv n body
        Right (fenv', mem', SFor iv n body', ev1, CNormal)
      SSwitch c cases def -> do
        (c', fenv1, ev1) <- repairExprL2 t fenv tenv mem c
        (vc, kc, mem1) <- either (Left . show) Right (evalStateWith t fenv1 tenv mem c')
        let pk = promote t kc
            v = convertTo t pk vc
            matched =
              [ j
              | (j, (lab, _)) <- zip [0 ..] cases
              , Just lv <- [constValueOf t lab]
              , convertTo t pk lv == v
              ]
            start = case matched of
              j : _ -> j
              [] -> length cases
            suffixBodies = map snd (drop start cases) ++ [def]
            suffixLens = map (length . snd) (drop start cases) ++ [length def]
        (fenv2, mem2, flat', ev2, ctrl) <- repairStmtsL2C t fenv1 tenv mem1 (concat suffixBodies)
        let (caseBodies', def') = splitByLens suffixLens flat'
            cases' = take start cases ++ zip (map fst (drop start cases)) caseBodies'
        Right (fenv2, mem2, SSwitch c' cases' def', ev1 ++ ev2, if ctrl == CBreak then CNormal else ctrl)
      SWhile c body -> do
        (fenv', mem', body', c', ev1) <- repairWhileLike False fenv mem body c
        Right (fenv', mem', SWhile c' body', ev1, CNormal)
      SDoWhile body c -> do
        (fenv', mem', body', c', ev1) <- repairWhileLike True fenv mem body c
        Right (fenv', mem', SDoWhile body' c', ev1, CNormal)
      SBreak -> Right (fenv, mem, SBreak, [], CBreak)
      SContinue -> Right (fenv, mem, SContinue, [], CContinue)
      SGoto lab -> Right (fenv, mem, SGoto lab, [], CNormal)
      SLabel lab s -> Right (fenv, mem, SLabel lab s, [], CNormal)
    splitByLens lens flat = go lens flat
      where
        go [] rest = ([], rest)
        go [_] rest = ([], rest)
        go (n : ns) rest = let (hd, tl) = splitAt n rest; (hs, d) = go ns tl in (hd : hs, d)
    repairWhileLike isDo fenv0 mem0 body0 c0 = goRestart 0 [] fenv0 body0 c0
      where
        goRestart iter allEvs fenv body c
          | iter > 300 = Left "loop UB repair did not converge"
          | otherwise = do
              (fenv', mem', body', c', passEvs) <- runPass fenv mem0 body c [] 0
              if null passEvs
                then Right (fenv', mem', body', c', allEvs)
                else goRestart (iter + 1) (allEvs ++ passEvs) fenv' body' c'
        runStep fenv mem body c
          | isDo = do
              (fenv1, mem1, body1, ev1, ctrl) <- repairStmtsL2C t fenv tenv mem body
              case ctrl of
                CBreak -> Right (fenv1, mem1, body1, c, ev1, False)
                _ -> do
                  (c1, fenv2, ev2) <- repairExprL2 t fenv1 tenv mem1 c
                  (vc, _, mem2) <- either (Left . show) Right (evalStateWith t fenv2 tenv mem1 c1)
                  Right (fenv2, mem2, body1, c1, ev1 ++ ev2, vc /= 0)
          | otherwise = do
              (c1, fenv1, ev1) <- repairExprL2 t fenv tenv mem c
              (vc, _, mem1) <- either (Left . show) Right (evalStateWith t fenv1 tenv mem c1)
              if vc == 0
                then Right (fenv1, mem1, body, c1, ev1, False)
                else do
                  (fenv2, mem2, body1, ev2, ctrl) <- repairStmtsL2C t fenv1 tenv mem1 body
                  Right (fenv2, mem2, body1, c1, ev1 ++ ev2, ctrl /= CBreak)
        runPass fenv mem body c evs steps
          | steps > 100000 = Left "loop repair iteration limit exceeded"
          | otherwise = do
              (fenv1, mem1, body1, c1, ev1, cont) <- runStep fenv mem body c
              if cont then runPass fenv1 mem1 body1 c1 (evs ++ ev1) (steps + 1) else Right (fenv1, mem1, body1, c1, evs ++ ev1)

-- | Iterate a @for@ loop and escalate any UB hit on any iteration to level 2,
-- restarting from iteration 0 after each change until a full pass is clean.
repairForLoop ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  String ->
  Int ->
  [Stmt] ->
  Either String (FuncMap, MemEnv, [Stmt], [RepairEvent])
repairForLoop t fenv0 tenv mem0 iv n = go (0 :: Int) [] fenv0
  where
    tenv' = Map.insert iv (TInt KInt) tenv
    go iter allEvs fenv body
      | iter > 300 = Left "loop UB repair did not converge"
      | otherwise = do
          (fenv', mem', body', passEvs) <- runPass fenv mem0 body [] 0
          if null passEvs
            then Right (fenv', mem', body', allEvs)
            else go (iter + 1) (allEvs ++ passEvs) fenv' body'
    runPass fenv mem body evs i
      | i >= n = Right (fenv, mem, body, evs)
      | otherwise = do
          (fenv1, mem1, body', ev1, ctrl) <- repairStmtsL2C t fenv tenv' (Map.insert iv (MVInt (toInteger i)) mem) body
          let mem2 = Map.delete iv mem1
          if ctrl == CBreak
            then Right (fenv1, mem2, body', evs ++ ev1)
            else runPass fenv1 mem2 body' (evs ++ ev1) (i + 1)

-- | A random array shape: one-dimensional (weighted) or two-dimensional.
genDims :: Gen [Integer]
genDims =
  frequency
    [ (3, do n <- choose (3, 6); pure [n])
    , (2, do n1 <- choose (2, 3); n2 <- choose (2, 4); pure [n1, n2])
    ]

-- | The array type for a base kind and dimension lengths.
mkArrayType :: IntKind -> [Integer] -> CType
mkArrayType k dims = foldr (\n acc -> TArray acc n) (TInt k) dims

-- | All index combinations for the given dims, as literal expressions.
litIndices :: Target -> [Integer] -> [[Expr]]
litIndices t dims = [[lit t KInt j | j <- js] | js <- sequence [[0 .. d - 1] | d <- dims]]

-- | Element initializers for a struct/union/array value rooted at the given
-- lvalue expression: one assignment per scalar leaf (union members are all
-- written, so every byte is initialized and later reads of any member are
-- defined).
fieldInitStmts :: Env -> Expr -> CType -> Gen [Stmt]
fieldInitStmts env0 base ty0 = go base ty0
  where
    t = envTarget env0
    memberValueTy = \case
      TBitField (TInt k) w -> TInt (bfPromotedKind t k w)
      fty -> fty
    go prefix = \case
      TStruct fs -> concat <$> mapM (\(f, fty) -> go (Expr (memberValueTy fty) (Member prefix f)) fty) fs
      TUnion fs -> concat <$> mapM (\(f, fty) -> go (Expr (memberValueTy fty) (Member prefix f)) fty) fs
      TBitField (TInt k) _ -> do
        v <- frequency [(6, genValue t k), (1, genValue t KLLong)]
        ie <- genInitializer env0 v
        pure [SLvalueAssign prefix ie]
      TFunPtr ret ps -> do
        let cands = [f | (f, sig) <- envFuncs env0, fsRet sig == ret, fsParams sig == ps]
        case cands of
          [] -> pure []
          _ -> do
            f <- elements cands
            let fty = TFunPtr ret ps
            pure [SLvalueAssign prefix (Expr fty (AddrOf (Expr fty (Var f))))]
      TArray e n ->
        let dims = arrayDims (exprType prefix)
         in concat <$> forM [0 .. n - 1] (\j -> go (Expr e (Index prefix dims [lit t KInt j])) e)
      TInt k -> do
        v <- frequency [(6, genValue t k), (1, genValue t KLLong)]
        ie <- genInitializer env0 v
        pure [SLvalueAssign prefix ie]
      _ -> pure []

-- | Local structs/unions (a matched pair of one struct type, one union), an
-- array of the struct type initialized by copying the first, and pointers
-- to them. Returns decls, initialization statements, struct variables,
-- struct arrays, and struct pointers.
genStructs ::
  Env ->
  Gen ([VarDecl], [Stmt], [(String, CType)], [(String, CType, Integer)], [(String, CType)])
genStructs env0 = do
  let t = envTarget env0
      fpSigs = map snd (envFuncs env0)
  styA <- genStructTypeWithFp fpSigs 1
  styU <- genStructTypeWithFp fpSigs 1
  let mkDecl nm sty = VarDecl nm (typeName sty) Nothing False
      decls = [mkDecl "st0" styA, mkDecl "st1" styA, mkDecl "stu0" styU]
  fieldInits <- concat <$> mapM (\(nm, sty) -> fieldInitStmts env0 (Expr sty (Var nm)) sty) [("st0", styA), ("st1", styA), ("stu0", styU)]
  let arrDecl = mkDecl "sarr0" (TArray styA 2)
      arrBase = Expr (TArray styA 2) (Var "sarr0")
      elemE j = Expr styA (Index arrBase [2] [lit t KInt j])
      copyInits = [SLvalueAssign (elemE j) (Expr styA (Var "st0")) | j <- [0, 1]]
  overInits <- concat <$> forM [0, 1] (\j -> case fieldsOf styA of
    (f, fk@(TInt _)) : _ -> do
      v <- genValue t (case fk of TInt kk -> kk; _ -> KInt)
      ie <- genInitializer env0 v
      pure [SLvalueAssign (Expr fk (Member (elemE j) f)) ie]
    _ -> pure [])
  let ptrDecls =
        [ VarDecl "sp0" (typeName (TPtr styA)) (Just (Expr (TPtr styA) (AddrOf (Expr styA (Var "st0"))))) False
        , VarDecl "sp1" (typeName (TPtr styA)) (Just (Expr (TPtr styA) (AddrOf (elemE 0)))) False
        , VarDecl "spu0" (typeName (TPtr styU)) (Just (Expr (TPtr styU) (AddrOf (Expr styU (Var "stu0"))))) False
        ]
  pure (decls ++ [arrDecl] ++ ptrDecls, fieldInits ++ copyInits ++ overInits, [("st0", styA), ("st1", styA), ("stu0", styU)], [("sarr0", styA, 2)], [("sp0", styA), ("sp1", styA), ("spu0", styU)])

-- | A static initializer expression for a global of the given type:
-- a literal for scalars and bit-fields, a brace list for aggregates
-- (a union initializes its first member, as C requires).
genStaticInit :: Env -> CType -> Gen Expr
genStaticInit env0 = go
  where
    t = envTarget env0
    scalar k = do
      v <- frequency [(6, genValue t k), (1, genValue t KLLong)]
      genInitializer env0 v
    go = \case
      TInt k -> scalar k
      TBitField (TInt k) _ -> scalar k
      TArray el n -> do
        es <- replicateM (fromIntegral n) (go el)
        pure (Expr (TArray el n) (InitList es))
      sty@(TStruct fs) -> do
        es <- mapM (go . snd) fs
        pure (Expr sty (InitList es))
      sty@(TUnion fs) -> case fs of
        (_, fty) : _ -> do
          e <- go fty
          pure (Expr sty (InitList [e]))
        [] -> pure (Expr sty (InitList []))
      _ -> pure (lit t KInt 0)

-- | Generate small globals: a few scalars with literal initializers (constant
-- expressions, as static storage requires), a few 1-D/2-D arrays (left
-- zero-initialized by static storage), and sometimes a pointer global
-- initialized to an earlier global scalar or a 1-D global array.
genGlobals ::
  Env ->
  Gen ([VarDecl], [(String, IntKind, [Integer])], [(String, IntKind)], [(String, CType)], [(String, CType, Integer)])
genGlobals env0 = do
  let t = envTarget env0
  nScalars <- choose (1, 3 :: Int)
  scalarInfos <- forM [0 .. nScalars - 1] $ \i -> do
    k <- elements allKinds
    v <- frequency [(6, genValue t k), (1, genValue t KLLong)]
    ini <- genInitializer env0 v
    ws <- genSpelling k
    pure (VarDecl ("g" ++ show i) (TypeName ws (TInt k)) (Just ini) False, ("g" ++ show i, k))
  nArrs <- choose (2, 3 :: Int)
  arrInfos <- forM [0 .. nArrs - 1] $ \i -> do
    ek <- frequency [(1, elements narrowKinds), (1, elements allKinds)]
    dims <- genDims
    ws <- genSpelling ek
    let name = "garr" ++ show i
        aty = mkArrayType ek dims
    useInit <- frequency [(1, pure True), (1, pure False)]
    ini <- if useInit then Just <$> genStaticInit env0 aty else pure Nothing
    pure (VarDecl name (TypeName ws aty) ini False, (name, ek, dims))
  styG <- genStructType 1
  styGA <- genStructType 1
  gInit <- frequency [(1, pure True), (1, pure False)]
  gaInit <- frequency [(1, pure True), (1, pure False)]
  gstIni <- if gInit then Just <$> genStaticInit env0 styG else pure Nothing
  gsaIni <- if gaInit then Just <$> genStaticInit env0 (TArray styGA 2) else pure Nothing
  let scalarDecls = [d | (d, _) <- scalarInfos]
      scalarList = [s | (_, s) <- scalarInfos]
      arrDecls = [d | (d, _) <- arrInfos]
      arrList = [a | (_, a) <- arrInfos]
      structDecls =
        [ VarDecl "gst0" (typeName styG) gstIni False
        , VarDecl "gsarr0" (typeName (TArray styGA 2)) gsaIni False
        ]
  usePtr <- frequency [(1, pure True), (1, pure False)]
  let arr1d = [(a, ek, n) | (a, ek, [n]) <- arrList]
  ptrDecls <-
    if not usePtr || null arr1d
      then pure []
      else do
        (aname, ek, n) <- elements arr1d
        ws <- genSpelling ek
        pure [VarDecl "gp0" (TypeName ws (TPtr (TInt ek))) (Just (Expr (TArray (TInt ek) n) (Var aname))) False]
  pure (scalarDecls ++ arrDecls ++ structDecls ++ ptrDecls, arrList, scalarList, [("gst0", styG)], [("gsarr0", styGA, 2)])

-- | Generate 3 to 5 local arrays (with element initialization statements) and
-- 3 to 5 local pointers initialized to local/global scalars or 1-D arrays.
-- The returned array list also includes the global arrays (indexable and
-- assignable from main).
genArraysAndPtrs ::
  Env ->
  [(String, IntKind)] ->
  [(String, IntKind)] ->
  [(String, IntKind, [Integer])] ->
  Gen ([VarDecl], [Stmt], [(String, IntKind, [Integer])], [(String, IntKind)], [String])
genArraysAndPtrs env0 scalars gScalars gArrs = do
  let t = envTarget env0
  nArrs <- choose (3, 5 :: Int)
  arrInfos <- forM [0 .. nArrs - 1] $ \i -> do
    ek <- frequency [(1, elements narrowKinds), (1, elements allKinds)]
    dims <- genDims
    ws <- genSpelling ek
    let name = "arr" ++ show i
        decl = VarDecl name (TypeName ws (mkArrayType ek dims)) Nothing False
    inits <- forM (litIndices t dims) $ \idxs -> do
      v <- frequency [(6, genValue t ek), (1, genValue t KLLong)]
      ie <- genInitializer env0 v
      pure (SIndexAssign name dims idxs ie)
    pure (decl, inits, (name, ek, dims))
  let arrDecls = [d | (d, _, _) <- arrInfos]
      arrInitStmts = concat [is | (_, is, _) <- arrInfos]
      arrList = [info | (_, _, info) <- arrInfos] ++ gArrs
      arr1d = [(a, ek, n) | (a, ek, [n]) <- arrList]
      allScalars = gScalars ++ scalars
  nPtrs <- choose (3, 5 :: Int)
  ptrInfos <- forM [0 .. nPtrs - 1] $ \i -> do
    let name = "pt" ++ show i
    useArr <- frequency [(1, pure True), (2, pure False)]
    if useArr && not (null arr1d)
      then do
        (aname, ek, n) <- elements arr1d
        ws <- genSpelling ek
        let decl = VarDecl name (TypeName ws (TPtr (TInt ek))) (Just (Expr (TArray (TInt ek) n) (Var aname))) False
        pure (decl, (name, ek), [])
      else do
        (x, ek) <- elements allScalars
        ws <- genSpelling ek
        let decl = VarDecl name (TypeName ws (TPtr (TInt ek))) (Just (Expr (TPtr (TInt ek)) (AddrOf (Expr (TInt ek) (Var x))))) False
        pure (decl, (name, ek), [x])
  let ptrDecls = [d | (d, _, _) <- ptrInfos]
      ptrList = [info | (_, info, _) <- ptrInfos]
      addrTaken = nub (concat [xs | (_, _, xs) <- ptrInfos])
  pure (arrDecls ++ ptrDecls, arrInitStmts, arrList, ptrList, addrTaken)

-- | Local function-pointer variables and one array of function pointers,
-- initialized from helper designators. Returns declarations and element
-- initialization statements for the array.
genFuncPtrs :: Target -> [(String, FuncSig)] -> Gen ([VarDecl], [Stmt])
genFuncPtrs t sigs = do
  nFp <- choose (1, 2 :: Int)
  varInfos <- forM [0 .. nFp - 1] $ \i -> do
    (f, sig) <- elements sigs
    let fty = TFunPtr (fsRet sig) (fsParams sig)
    pure (VarDecl ("fp" ++ show i) (typeName fty) (Just (designator f fty)) False)
  useArr <- frequency [(1, pure False), (2, pure True)]
  (arrDecls, arrInits) <-
    if not useArr
      then pure ([], [])
      else do
        (f0, sig) <- elements sigs
        let fty = TFunPtr (fsRet sig) (fsParams sig)
            aty = TArray fty 3
            sameSig = [f | (f, s2) <- sigs, fsRet s2 == fsRet sig, fsParams s2 == fsParams sig]
        inits <- forM [0, 1, 2] $ \j -> do
          f <- elements sameSig
          pure (SLvalueAssign (Expr fty (Index (Expr aty (Var "fparr0")) [3] [lit t KInt j])) (designator f fty))
        pure ([VarDecl "fparr0" (typeName aty) Nothing False], inits)
  pure (varInfos ++ arrDecls, arrInits)
  where
    designator f fty = Expr fty (AddrOf (Expr fty (Var f)))

-- | A runnable program, already UB-repaired, plus its type-probe twin.
genProgram :: Target -> GenConfig -> Gen (Either String GenResult)
genProgram t cfg = do
  let env0 = Env t cfg [] [] False False [] (cfgMaxDepth cfg) 0 [] []
  -- Globals are generated first so helper functions can read and write
  -- them (their bodies see the global variables in scope).
  (globals, gArrs, gScalars, gStructs, gStructArrs) <- genGlobals env0
  let globalVars = [(vdName v, tnType (vdTypeName v)) | v <- globals]
      funcEnv0 = env0 {envVars = globalVars, envMutable = gScalars}
  mFuncs <- genFuncs funcEnv0
  case mFuncs of
    Left err -> pure (Left err)
    Right funcs0 -> do
      scalarVars <- genVars env0
      let assignableLocal = [(vdName v, k) | v <- scalarVars, TInt k <- [tnType (vdTypeName v)]]
          assignable = gScalars ++ assignableLocal
      (memVars, arrInitStmts, arrList, ptrList, addrTaken) <- genArraysAndPtrs env0 assignableLocal gScalars gArrs
      (structDecls, structInitStmts, structVarsL, structArrsL, structPtrs) <- genStructs (env0 {envFuncs = Map.toList (funcEnvOf funcs0)})
      (fpDecls, fpInitStmts) <- genFuncPtrs t (Map.toList (funcEnvOf funcs0))
      let vars = scalarVars ++ memVars ++ structDecls ++ fpDecls
          structVarsAll = gStructs ++ structVarsL
          structArrsAll = gStructArrs ++ structArrsL
          fenv = funcEnvOf funcs0
          fenvList = Map.toList fenv
          fmap0 = funcMapOf funcs0
          env =
            env0
              { envConfig = cfg {cfgPointers = True}
              , envVars = [(vdName v, tnType (vdTypeName v)) | v <- globals ++ vars]
              , envMutable = assignable
              , envAllowEffects = True
              , envAllowDeref = True
              , envFuncs = fenvList
              , envAllFuncs = fenvList
              , envCallBudget = 2
              }
          tenv = Map.union (typeEnvOf vars) (typeEnvOf globals)
      case memEnvOfGlobals t globals >>= \gm -> snd <$> memEnvOfWith t (typeEnvOf globals) gm vars >>= \m0 -> fst <$> evalStmtsWith t fmap0 tenv m0 (structInitStmts ++ arrInitStmts ++ fpInitStmts) of
        Left err -> pure (Left err)
        Right mem0 -> do
          res <- genBlock env fenv assignable arrList ptrList structVarsAll structArrsAll structPtrs tenv fmap0 mem0 (0 :: Int) (max 1 (cfgExprs cfg `div` 2))
          case res of
            Left err -> pure (Left err)
            Right (fmap1, stmts, evs, mutated) -> do
              let funcs1 = [fromMaybe f (Map.lookup (fnName f) fmap1) | f <- funcs0]
                  scalarPrints =
                    [ SPrint (Expr (TInt k) (Var x))
                    | x <- nub (mutated ++ addrTaken)
                    , Just (TInt k) <- [Map.lookup x tenv]
                    ]
                  arrPrints =
                    [ SPrint (Expr (TInt ek) (Index (Expr (mkArrayType ek dims) (Var a)) dims idxs))
                    | (a, ek, dims) <- arrList
                    , idxs <- litIndices t dims
                    ]
                  ptrPrints =
                    [ SPrint (Expr (TInt pk) (Deref (Expr (TPtr (TInt pk)) (Var p))))
                    | (p, pk) <- ptrList
                    ]
                  structPrints =
                    [ SPrint (Expr (TInt fk) (Member (Expr sty (Var nm)) f))
                    | (nm, sty) <- structVarsAll
                    , (f, fty) <- fieldsOf sty
                    , Just fk <- [fieldValueKind t fty]
                    ]
                      ++ [ SPrint (Expr (TInt fk) (Member (Expr sty (Index (Expr (TArray sty n) (Var a)) [n] [lit t KInt 0])) f))
                         | (a, sty, n) <- structArrsAll
                         , (f, fty) <- fieldsOf sty
                         , Just fk <- [fieldValueKind t fty]
                         ]
                  prog = Program funcs1 globals vars (structInitStmts ++ arrInitStmts ++ fpInitStmts ++ stmts ++ scalarPrints ++ arrPrints ++ ptrPrints ++ structPrints)
              probe <- genProbeProgram env prog
              pure $ do
                checkProgram t prog
                checkProbeProgram t probe
                unless (null (progStmts prog)) (void (expectedOutput t prog))
                pure (GenResult prog probe evs)
  where
    genChecked eenv fenv te dLo dHi = do
      k <- genKind
      d <- choose (dLo, dHi)
      e <- genExpr eenv {envDepth = d} (TInt k)
      pure $ do
        either (\err -> Left ("ill-typed expression: " ++ show err)) pure (checkAnnotationsWith t fenv te e)
        const (Right e) =<< checkSequencing e
    genRepaired eenv fenv te fm ve =
      genChecked eenv fenv te 2 (max 2 (cfgMaxDepth cfg))
        >>= either (pure . Left) (repairExprWith t fm te ve (cfgSkipToLevel2 cfg))
    genAssign eenv fenv assignable te fm ve = do
      (x, k) <- elements assignable
      -- The rhs must not touch the target at all: withoutPtrCalls removes
      -- pointer-parameter direct calls, but indirect calls bypass that
      -- filter (their targets are not in envFuncs), so the variable is
      -- removed from envVars too, blocking &x arguments and reads, and
      -- indirect-call targets that write it are banned outright.
      let eenv' = (withoutPtrCalls eenv) {envMutable = filter ((/= x) . fst) (envMutable eenv), envVars = filter ((/= x) . fst) (envVars eenv), envNoIndirectWrites = [x]}
      genRepaired eenv' fenv te fm ve >>= \case
        Left err -> pure (Left err)
        Right (e0, fm', ev) -> do
          -- Sometimes spell the narrowing explicitly: (lhsKind)rhs.
          doWrap <- frequency [(3, pure False), (1, pure True)]
          e <-
            if doWrap
              then do
                tn <- genSpelling k
                pure (Expr (TInt k) (Cast (TypeName tn (TInt k)) e0))
              else pure e0
          pure $ do
            (v, _, ve') <- either (Left . show) Right (evalStateWith t fm' te ve e)
            Right (fm', Map.insert x (MVInt (convertTo t k v)) ve', SAssign x e, ev, x : writesOf e)
    genRawIndex eenv fenv te arrList = do
      (a, _, dims) <- elements arrList
      let pureE = eenv {envAllowEffects = False, envAllowDeref = False}
      idxs <- mapM (genDimIndex pureE) dims
      let idxVars = concatMap varsOf idxs
          rhsEnv = (withoutPtrCalls eenv) {envMutable = filter ((`notElem` idxVars) . fst) (envMutable eenv), envVars = filter ((`notElem` idxVars) . fst) (envVars eenv), envNoIndirectWrites = idxVars}
      mrhs <- genChecked rhsEnv fenv te 1 (max 1 (cfgMaxDepth cfg - 1))
      pure (SIndexAssign a dims idxs <$> mrhs)
    genRawStmt eenv fenv assignable arrList ptrList te =
      let rawE ee = genChecked ee fenv te 1 (max 1 (cfgMaxDepth cfg - 1))
          rawAssign ee = do
            (x, _) <- elements assignable
            fmap (SAssign x) <$> rawE (withoutPtrCalls ee) {envMutable = filter ((/= x) . fst) (envMutable ee), envVars = filter ((/= x) . fst) (envVars ee), envNoIndirectWrites = [x]}
          rawDeref ee = do
            (p, _) <- elements ptrList
            fmap (SDerefAssign p) <$> rawE ee {envAllowEffects = False}
       in frequency $
            filter
              ((> 0) . fst)
              [ (4, rawAssign eenv)
              , (if null arrList then 0 else 3, genRawIndex eenv fenv te arrList)
              , (if null ptrList then 0 else 2, rawDeref eenv)
              , (2, fmap SPrint <$> rawE eenv)
              ,
                ( 2
                , do
                    mc <- rawE eenv
                    m1 <- rawAssign eenv
                    m2 <- rawAssign eenv
                    pure (SIf <$> mc <*> (pure <$> m1) <*> (pure <$> m2))
                )
              ]
    -- An optional @if (c) continue;@ for loop bodies. Callers place it
    -- after any counter increment so termination is preserved.
    genContinueIf eenv fenv te = do
      useIt <- frequency [(1, pure True), (1, pure False)]
      if not useIt
        then pure (Right [])
        else do
          mc <- genChecked eenv fenv te 1 2
          pure (fmap (\c -> [SIf c [SContinue] []]) mc)
    -- An optional @if (c) break;@ for loop bodies (break needs no
    -- placement care: it exits the loop outright).
    genBreakIf eenv fenv te = do
      useIt <- frequency [(1, pure True), (1, pure False)]
      if not useIt
        then pure (Right [])
        else do
          mc <- genChecked eenv fenv te 1 2
          pure (fmap (\c -> [SIf c [SBreak] []]) mc)
    genArm eenv fenv assignable te fm0 ve0 = go fm0 ve0 [] [] []
      where
        go fm ve acc evs mut 0 = pure (Right (fm, ve, reverse acc, evs, mut))
        go fm ve acc evs mut k =
          genAssign eenv fenv assignable te fm ve >>= \case
            Left err -> pure (Left err)
            Right (fm', ve', s, ev, xs) -> go fm' ve' (s : acc) (evs ++ ev) (xs ++ mut) (k - 1)
    genBlock eenv fenv assignable arrList ptrList structVars _structArrs _structPtrs te fm0 ve0 li0 = go fm0 ve0 li0 [] [] []
      where
        go fm _ _ acc evs mut 0 = pure (Right (fm, reverse acc, evs, mut))
        go fm ve li acc evs mut remN = do
          -- Loop counters must be variables no call can write: the body is
          -- generated without the counter, but a helper call could still
          -- write it if it is a global the helper assigns.
          let callWrites = nub (concatMap fsWrites (Map.elems fenv))
              counters = [(x, k) | (x, k) <- assignable, k `elem` [KInt, KUInt, KLong, KULong, KLLong, KULLong, KShort, KUShort], x `notElem` callWrites]
              structCopyDsts =
                [ (nm, sty)
                | (nm, sty) <- structVars
                , let others = [x | (x, ty) <- envVars eenv, ty == sty, x /= nm] ++ [x | (x, ty) <- envVars eenv, ty == TPtr sty] ++ [x | (x, TArray ety _) <- envVars eenv, ety == sty]
                , not (null others)
                ]
              memberAssignCands = [(Expr (TInt fk) (Member base f), fk) | (base, bty) <- memberBases eenv, (f, fty) <- fieldsOf (pointeeOf bty), Just fk <- [fieldValueKind t fty]]
          choice <-
            frequency
              [ (4, pure (0 :: Int))
              , (4, pure 1)
              , (2, pure 2)
              , (2, pure 3)
              , (if null arrList then 0 else 3, pure 4)
              , (if null ptrList then 0 else 3, pure 5)
              , (if null ptrList then 0 else 2, pure 6)
              , (3, pure 7)
              , (if null counters then 0 else 2, pure 8)
              , (2, pure 9)
              , (if null structCopyDsts then 0 else 2, pure 10)
              , (if null memberAssignCands then 0 else 3, pure 11)
              ]
          case choice of
            0 ->
              genRepaired eenv fenv te fm ve >>= \case
                Left err -> pure (Left err)
                Right (e, fm', ev) -> case evalStateWith t fm' te ve e of
                  Left f -> pure (Left (show f))
                  Right (_, _, ve') -> go fm' ve' li (SPrint e : acc) (evs ++ ev) (writesOf e ++ mut) (remN - 1)
            1 ->
              genAssign eenv fenv assignable te fm ve >>= \case
                Left err -> pure (Left err)
                Right (fm', ve', s, ev, xs) -> go fm' ve' li (s : acc) (evs ++ ev) (xs ++ mut) (remN - 1)
            2 ->
              genRepaired eenv fenv te fm ve >>= \case
                Left err -> pure (Left err)
                Right (c, fm1, evc) -> case evalStateWith t fm1 te ve c of
                  Left f -> pure (Left (show f))
                  Right (vc, _, ve1) -> do
                    nt <- choose (1, 3 :: Int)
                    ne <- choose (1, 3 :: Int)
                    rt <- genArm eenv fenv assignable te fm1 ve1 nt
                    case rt of
                      Left err -> pure (Left err)
                      Right (fm2, veT, ts, evT, mT) -> do
                        re <- genArm eenv fenv assignable te fm2 ve1 ne
                        case re of
                          Left err -> pure (Left err)
                          Right (fm3, veE, es, evE, mE) ->
                            let (ve', m') = if vc /= 0 then (veT, mT) else (veE, mE)
                             in go fm3 ve' li (SIf c ts es : acc) (evs ++ evc ++ evT ++ evE) (writesOf c ++ m' ++ mut) (remN - 1)
            3 -> do
              let iv = "k" ++ show li
                  eenv' = eenv {envVars = (iv, TInt KInt) : envVars eenv}
                  te' = Map.insert iv (TInt KInt) te
              n <- choose (2, 5)
              rawRes <- sequence <$> (choose (2, 4) >>= flip replicateM (genRawStmt eenv' fenv assignable arrList ptrList te'))
              mcont <- genContinueIf eenv' fenv te'
              mbreak <- genBreakIf eenv' fenv te'
              case (rawRes, mcont, mbreak) of
                (Right rawBody0, Right contStmts, Right breakStmts) -> case repairForLoop t fm te ve iv n (rawBody0 ++ breakStmts ++ contStmts) of
                  Left err -> pure (Left err)
                  Right (fm', ve', body', evL) ->
                    let mL = concatMap (filter (/= iv) . stmtWrites) body'
                     in go fm' ve' (li + 1) (SFor iv n body' : acc) (evs ++ evL) (mL ++ mut) (remN - 1)
                (Left err, _, _) -> pure (Left err)
                (_, Left err, _) -> pure (Left err)
                (_, _, Left err) -> pure (Left err)
            4 ->
              genRawIndex eenv fenv te arrList >>= \case
                Left err -> pure (Left err)
                Right s -> case repairStmtsL2 t fm te ve [s] of
                  Left err -> pure (Left err)
                  Right (fm', ve', [s'], ev1) -> go fm' ve' li (s' : acc) (evs ++ ev1) (stmtWrites s' ++ mut) (remN - 1)
                  Right _ -> pure (Left "unexpected repair result for index assign")
            5 -> do
              (p, _) <- elements ptrList
              genRepaired eenv {envAllowEffects = False} fenv te fm ve >>= \case
                Left err -> pure (Left err)
                Right (e, fm', ev) -> case evalStmtsWith t fm' te ve [SDerefAssign p e] of
                  Left err -> pure (Left err)
                  Right (ve', _) -> go fm' ve' li (SDerefAssign p e : acc) (evs ++ ev) (p : mut) (remN - 1)
            6 -> do
              (p, pk) <- elements ptrList
              pe0 <- genPtrTarget eenv {envDepth = 2} pk
              case repairExprL2 t fm te ve pe0 of
                Left err -> pure (Left err)
                Right (pe, fm', ev1) -> case evalStmtsWith t fm' te ve [SPtrAssign p pe] of
                  Left err -> pure (Left err)
                  Right (ve', _) -> go fm' ve' li (SPtrAssign p pe : acc) (evs ++ ev1) (p : mut) (remN - 1)
            7 -> do
              -- switch: dense, sparse or negative case values in the promoted
              -- type's range, bodies with optional break (fallthrough).
              let genCaseBody = do
                    nb <- choose (1, 2)
                    mbs <- sequence <$> replicateM nb (genRawStmt eenv fenv assignable arrList ptrList te)
                    brk <- frequency [(1, pure True), (1, pure False)]
                    pure $ case mbs of
                      Left err -> Left err
                      Right bs -> Right (bs, brk)
                  initBreak = \case
                    (bs, True) -> bs ++ [SBreak]
                    (bs, False) -> bs
              mcond <- genChecked eenv fenv te 1 2
              case mcond of
                Left err -> pure (Left err)
                Right condE0 -> do
                  -- A wide bit-field anywhere in the discriminant is a
                  -- gcc/clang divergence (gcc sees through comma/unary):
                  -- gcc converts case values to the field's
                  -- width-truncated type (probed), clang uses the promoted
                  -- type. Cast it to the promoted kind so both agree; the
                  -- cast is a no-op value-wise. (Bit-fields that promote
                  -- to int already agree and are left alone.)
                  let isWideBfMember (Expr _ (Member base f)) = case fieldTypeOf (pointeeOf (decay (exprType base))) f of
                        Just (TBitField (TInt dk) w) -> bfPromotedKind t dk w == dk && w < toInteger (intBits t dk)
                        _ -> False
                      isWideBfMember _ = False
                      containsWideBf = any (\(_, s) -> isWideBfMember s) (universe condE0)
                      condE = case decay (exprType condE0) of
                        TInt k | containsWideBf -> castExpr k condE0
                        _ -> condE0
                      pk = case decay (exprType condE) of
                        TInt k -> promote t k
                        _ -> KInt
                  nCases <- choose (2, 4 :: Int)
                  mode <- choose (0, 2 :: Int)
                  vals0 <-
                    case mode of
                      0 -> take nCases <$> shuffle [max (kindMin t pk) (-8) .. min (kindMax t pk) 12]
                      1 -> do
                        vs <- replicateM (2 * nCases) (genValueIn (kindMin t pk) (kindMax t pk))
                        pure (take nCases (nub vs))
                      _ -> do
                        vs <- replicateM (2 * nCases) (genValueIn (kindMin t pk) (min (kindMax t pk) 4))
                        pure (take nCases (nub vs))
                  let vals = vals0 ++ [v | v <- [kindMin t pk .. min (kindMax t pk) 12], v `notElem` vals0]
                      chosen = take nCases vals
                  bodies <- mapM (\_ -> genCaseBody) chosen
                  hasDef <- frequency [(2, pure True), (1, pure False)]
                  mdef <- if hasDef then genCaseBody else pure (Right ([], False))
                  case (sequence bodies, mdef) of
                    (Left err, _) -> pure (Left err)
                    (_, Left err) -> pure (Left err)
                    (Right caseBs, Right defPair) ->
                      let stmt = SSwitch condE (zip (map (constExpr t pk) chosen) (map initBreak caseBs)) (initBreak defPair)
                       in case repairStmtsL2 t fm te ve [stmt] of
                            Left err -> pure (Left err)
                            Right (fm', ve', [stmt'], ev1) -> go fm' ve' li (stmt' : acc) (evs ++ ev1) (stmtWrites stmt' ++ mut) (remN - 1)
                            Right _ -> pure (Left "unexpected repair result for switch")
            8 -> do
              -- while / do-while over a dedicated counter the body cannot touch.
              (x, xk) <- elements counters
              isDo <- frequency [(1, pure True), (1, pure False)]
              n <- choose (2, 5 :: Int)
              let assignable' = filter ((/= x) . fst) assignable
                  ptrList' = [(p, k) | (p, k) <- ptrList, k /= xk]
                  eenv' =
                    eenv
                      { envMutable = filter ((/= x) . fst) (envMutable eenv)
                      , envVars = [(v, ty) | (v, ty) <- envVars eenv, ty /= TPtr (TInt xk), v /= x]
                      }
                  incrStmt = SAssign x (binary t Add (Expr (TInt xk) (Var x)) (lit t KInt 1))
                  condE = binary t Lt (Expr (TInt xk) (Var x)) (lit t KInt (toInteger n))
                  initStmt = SAssign x (lit t KInt 0)
              nb <- choose (1, 3)
              mbs <- sequence <$> replicateM nb (genRawStmt eenv' fenv assignable' arrList ptrList' te)
              mcont <- genContinueIf eenv' fenv te
              mbreak <- genBreakIf eenv' fenv te
              case (mbs, mcont, mbreak) of
                (Left err, _, _) -> pure (Left err)
                (_, Left err, _) -> pure (Left err)
                (_, _, Left err) -> pure (Left err)
                (Right body0, Right contStmts, Right breakStmts) ->
                  let fullBody = breakStmts ++ body0 ++ [incrStmt] ++ contStmts
                      loopStmt = if isDo then SDoWhile fullBody condE else SWhile condE fullBody
                      pattern = [initStmt, loopStmt]
                   in case repairStmtsL2 t fm te ve pattern of
                        Left err -> pure (Left err)
                        Right (fm', ve', pattern', ev1) -> go fm' ve' li (reverse pattern' ++ acc) (evs ++ ev1) (concatMap stmtWrites pattern' ++ mut) (remN - 1)
            9 -> do
              -- goto: forward over skipped statements, or a backward
              -- counter loop labelled at its first body statement.
              lab <- pure ("L" ++ show li)
              backward <- frequency [(1, pure True), (1, pure False)]
              if backward && not (null counters)
                then do
                  (x, xk) <- elements counters
                  n <- choose (2, 4 :: Int)
                  let assignable' = filter ((/= x) . fst) assignable
                      ptrList' = [(p, k) | (p, k) <- ptrList, k /= xk]
                      eenv' =
                        eenv
                          { envMutable = filter ((/= x) . fst) (envMutable eenv)
                          , envVars = [(v, ty) | (v, ty) <- envVars eenv, ty /= TPtr (TInt xk), v /= x]
                          }
                      incrStmt = SAssign x (binary t Add (Expr (TInt xk) (Var x)) (lit t KInt 1))
                      condE = binary t Lt (Expr (TInt xk) (Var x)) (lit t KInt (toInteger n))
                      initStmt = SAssign x (lit t KInt 0)
                  nb <- choose (1, 3)
                  mbs <- sequence <$> replicateM nb (genRawStmt eenv' fenv assignable' arrList ptrList' te)
                  case mbs of
                    Left err -> pure (Left err)
                    Right (b1 : bs) ->
                      let pattern = [initStmt, SLabel lab b1] ++ bs ++ [incrStmt, SIf condE [SGoto lab] []]
                       in case repairStmtsL2 t fm te ve pattern of
                            Left err -> pure (Left err)
                            Right (fm', ve', pattern', ev1) -> go fm' ve' (li + 1) (reverse pattern' ++ acc) (evs ++ ev1) (concatMap stmtWrites pattern' ++ mut) (remN - 1)
                    Right [] -> pure (Left "empty goto body")
                else do
                  nSkip <- choose (1, 2)
                  mskip <- sequence <$> replicateM nSkip (genRawStmt eenv fenv assignable arrList ptrList te)
                  mhead <- genRawStmt eenv fenv assignable arrList ptrList te
                  case (mskip, mhead) of
                    (Right skipped, Right headStmt) ->
                      let pattern = [SGoto lab] ++ skipped ++ [SLabel lab headStmt]
                       in case repairStmtsL2 t fm te ve pattern of
                            Left err -> pure (Left err)
                            Right (fm', ve', pattern', ev1) -> go fm' ve' (li + 1) (reverse pattern' ++ acc) (evs ++ ev1) (concatMap stmtWrites pattern' ++ mut) (remN - 1)
                    (Left err, _) -> pure (Left err)
                    (_, Left err) -> pure (Left err)
            10 -> do
              (dst, sty) <- elements structCopyDsts
              rhsE <- genStructValue eenv {envVars = filter ((/= dst) . fst) (envVars eenv)} sty
              case repairStmtsL2 t fm te ve [SLvalueAssign (Expr sty (Var dst)) rhsE] of
                Left err -> pure (Left err)
                Right (fm', ve', [stmt'], ev1) -> go fm' ve' li (stmt' : acc) (evs ++ ev1) (stmtWrites stmt' ++ mut) (remN - 1)
                Right _ -> pure (Left "unexpected repair result for struct assign")
            _ -> do
              (lhs, _) <- elements memberAssignCands
              let rootVar = case [x | (_, Expr _ (Var x)) <- universe lhs] of
                    (x : _) -> Just x
                    [] -> Nothing
                  eenvRhs = case rootVar of
                    Just rv -> eenv {envVars = filter ((/= rv) . fst) (envVars eenv), envMutable = filter ((/= rv) . fst) (envMutable eenv)}
                    Nothing -> eenv
              -- Sometimes a compound-style update @lhs = lhs op rhs@ (the
              -- plain-assignment spelling of @lhs op= rhs@, which the AST
              -- has no node for on members): the read of @lhs@ in the rhs
              -- is sequenced before the store, and the other operand is
              -- pure and cannot touch the root variable. This exercises
              -- bit-field read-modify-write as well as plain member stores.
              compound <- frequency [(3, pure False), (2, pure True)]
              -- No shift ops on a bit-field lhs: gcc's UBSan validates the
              -- count against the field width (see 'withoutStructVars' in
              -- FuzzGen.Gen), so a bit-field is never a shift operand.
              let isBfLhs = case exprNode lhs of { Member base f -> case fieldTypeOf (pointeeOf (decay (exprType base))) f of { Just (TBitField _ _) -> True; _ -> False }; _ -> False }
              mrhs <-
                if compound
                  then do
                    op <- elements ([Mul, Div, Mod, Add, Sub, BitAnd, BitXor, BitOr] ++ if isBfLhs then [] else [Shl, Shr])
                    moth <- genChecked ((withoutPtrCalls eenvRhs) {envAllowEffects = False}) fenv te 1 (max 1 (cfgMaxDepth cfg - 1))
                    pure (fmap (binary t op lhs) moth)
                  else genChecked eenvRhs fenv te 1 (max 1 (cfgMaxDepth cfg - 1))
              case mrhs of
                Left err -> pure (Left err)
                Right rhsE -> case repairStmtsL2 t fm te ve [SLvalueAssign lhs rhsE] of
                  Left err -> pure (Left err)
                  Right (fm', ve', [stmt'], ev1) -> go fm' ve' li (stmt' : acc) (evs ++ ev1) (stmtWrites stmt' ++ mut) (remN - 1)
                  Right _ -> pure (Left "unexpected repair result for member assign")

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
      vars = progGlobals prog ++ progVars prog ++ loopVars ++ ptrVars
      penv =
        env
          { envConfig = (envConfig env) {cfgPointers = True}
          , envVars = [(vdName v, tnType (vdTypeName v)) | v <- vars]
          , envMutable = []
          , envAllowEffects = False
          , envAllowDeref = False
          , envCallBudget = 0
          }
  extra <- replicateM 8 $ do
    ty <- elements (map TInt [KInt, KLong, KULong] ++ pointerTypes penv)
    depth <- choose (1, 4)
    genExpr penv {envDepth = depth} ty
  let subs = [s | e <- progExprs prog ++ extra, (_, s) <- universe e, not (isBfProbeExcluded s), not (isInitListNode s)]
      isInitListNode (Expr _ (InitList _)) = True
      isInitListNode _ = False
      -- gcc's _Generic on a bare bit-field (or unary op on one) does not
      -- report the promoted type for rank>=int declared kinds, so those
      -- nodes are excluded from the probe set (their parents still match).
      isBfProbeExcluded e@(Expr _ n) = case n of
        Member base f -> isBitFieldOfBase base f
        Unary _ (Expr _ (Member base f)) -> isBitFieldOfBase base f
        Comma _ r -> containsBfNotFull r
        _ -> containsWideBf e
        where
          containsBfNotFull x = any (\(_, e) -> case e of Expr _ (Member b f) -> isBitFieldOfBase b f; _ -> False) (universe x)
          containsWideBf x = any (\(_, e) -> case e of Expr _ (Member b f) -> isWideBfOfBase b f; _ -> False) (universe x)
          isWideBfOfBase base f = case fieldTypeOf (pointeeOf (decay (exprType base))) f of
            Just (TBitField (TInt dk) w) -> bfPromotedKind (envTarget env) dk w == dk && w < toInteger (intBits (envTarget env) dk)
            _ -> False
      isBitFieldOfBase base f = case fieldTypeOf (pointeeOf (decay (exprType base))) f of
        Just (TBitField _ _) -> True
        _ -> False
  pure (ProbeProgram (progFuncs prog) (progGlobals prog) vars (nub subs))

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

funcDoc :: FuncDef -> Doc ann
funcDoc fn =
  vsep
    [ "static" <+> typeNameDoc (fnRet fn) <+> pretty (fnName fn) <> paramsDoc
    , "{"
    , indent 4 (vsep (map declDoc (fnVars fn) ++ map stmtDoc (fnBody fn) ++ ["return" <+> prettyExpr (fnReturn fn) <> ";"]))
    , "}"
    , ""
    ]
  where
    paramsDoc
      | null (fnParams fn) = "(void)"
      | otherwise =
          parens $
            hsep $
              punctuate "," [hsep (map pretty ws) <+> pretty (declarator ty p) | (p, TypeName ws ty) <- fnParams fn]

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
  SIndexAssign a _ idxs e ->
    pretty a <> foldMap (brackets . prettyExpr) idxs <+> "=" <+> prettyExprAt 1 e <> ";"
  SDerefAssign p e ->
    "*" <> pretty p <+> "=" <+> prettyExprAt 1 e <> ";"
  SPtrAssign p pe ->
    pretty p <+> "=" <+> prettyExprAt 1 pe <> ";"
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
  SSwitch c cases def ->
    vsep
      [ "switch (" <> prettyExpr c <> ") {"
      , indent 4 (vsep (map caseDoc cases ++ [defaultDoc]))
      , "}"
      ]
    where
      caseDoc (lab, body) =
        vsep ["case " <> prettyExpr lab <> ": {", indent 4 (vsep (map stmtDoc body)), "}"]
      defaultDoc =
        vsep ["default: {", indent 4 (vsep (map stmtDoc def)), "}"]
  SWhile c body ->
    vsep
      [ "while (" <> prettyExpr c <> ") {"
      , indent 4 (vsep (map stmtDoc body))
      , "}"
      ]
  SDoWhile body c ->
    vsep
      [ "do {"
      , indent 4 (vsep (map stmtDoc body))
      , "} while (" <> prettyExpr c <> ");"
      ]
  SBreak -> "break;"
  SContinue -> "continue;"
  SGoto lab -> "goto " <> pretty lab <> ";"
  SLabel lab s -> pretty lab <> ": " <> stmtDoc s
  SLvalueAssign lhs rhs -> prettyExpr lhs <+> "=" <+> prettyExprAt 1 rhs <> ";"

-- | All struct/union types occurring in a type, including nested field types.
collectFromType :: CType -> [CType]
collectFromType = \case
  sty@(TStruct fs) -> sty : concatMap (collectFromType . snd) fs
  sty@(TUnion fs) -> sty : concatMap (collectFromType . snd) fs
  TPtr e -> collectFromType e
  TFunPtr r ps -> collectFromType r ++ concatMap collectFromType ps
  TArray e _ -> collectFromType e
  TBitField e _ -> collectFromType e
  TInt _ -> []

-- | Definition documents for the given source types' struct/union types,
-- innermost first so nested references are already defined.
defDocsFor :: [CType] -> [Doc ann]
defDocsFor tys =
  map (pretty . structDefOf) $
    sortBy (\a b -> compare (structDepth a, structTag a) (structDepth b, structTag b)) $
      nub (concatMap collectFromType tys)

typeNamesInExprs :: [Expr] -> [CType]
typeNamesInExprs es =
  [ tnType tnm
  | e <- es
  , (_, Expr _ n) <- universe e
  , Just tnm <- [case n of Cast tnm _ -> Just tnm; SizeofType tnm -> Just tnm; _ -> Nothing]
  ]
    ++ map exprType es

funcTypeSources :: [FuncDef] -> [CType]
funcTypeSources fs =
  concatMap (\f -> tnType (fnRet f) : map (tnType . snd) (fnParams f) ++ map (tnType . vdTypeName) (fnVars f)) fs

renderProgram :: Program -> String
renderProgram p@(Program fs gs vs ss) =
  renderDoc
    ( vsep (prelude ++ defDocsFor (map (tnType . vdTypeName) (gs ++ vs) ++ funcTypeSources fs ++ typeNamesInExprs (allProgExprs p)) ++ map (\v -> "static" <+> declDoc v) gs ++ [""] ++ map funcDoc fs ++ [mainDoc vs (map stmtDoc ss)])
        <> line
    )

renderProbeProgram :: ProbeProgram -> String
renderProbeProgram pp =
  renderDoc
    ( vsep (prelude ++ defDocsFor (map (tnType . vdTypeName) (probeVars pp) ++ funcTypeSources (probeFuncs pp) ++ typeNamesInExprs (probeExprs pp)) ++ map (\v -> "static" <+> declDoc v) (probeGlobals pp) ++ [""] ++ map funcDoc (probeFuncs pp) ++ [mainDoc [v | v <- probeVars pp, vdName v `notElem` map vdName (probeGlobals pp)] (map probe (probeExprs pp))])
        <> line
    )
  where
    tys = probeTypes pp
    assocs = hsep (punctuate "," [typeNameDoc (typeName ty) <> ":" <+> pretty i | (i, ty) <- zip [0 :: Int ..] tys])
    probe e = printCall ("_Generic(" <> parens (prettyExpr e) <> "," <+> assocs <> ", default: 999)")

-- | The probe program's expected output: the index of each probe's type.
probeIndices :: ProbeProgram -> [Integer]
probeIndices pp = [toInteger (length (takeWhile (/= ty) (probeTypes pp))) | ty <- probeExpected pp]

-- | The type checker over a probe program.
checkProbeProgram :: Target -> ProbeProgram -> Either String ()
checkProbeProgram t pp = do
  let fenv = funcEnvOf (probeFuncs pp)
  forM_ (zip [0 :: Int ..] (probeExprs pp)) $ \(i, e) ->
    either (\(TypeError p m) -> Left ("probe " ++ show i ++ " at " ++ show p ++ ": " ++ m)) pure $
      checkAnnotationsWith t fenv (typeEnvOf (probeVars pp)) e
