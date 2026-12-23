-- | The type checker: derives every node's C type bottom-up from the
-- variables' declared types, constant spellings and type names alone,
-- ignoring the generator's annotations, then compares. It runs as an
-- assertion on every generated program.
module FuzzGen.TypeCheck
  ( TypeEnv
  , FuncEnv
  , TypeError (..)
  , inferType
  , inferTypeWith
  , checkAnnotations
  , checkAnnotationsWith
  , checkSequencing
  , checkTypeName
  , baseKindOf
  , constValueOf
  )
where

import Control.Monad (forM_, unless, when, zipWithM, zipWithM_)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import Data.Set (Set)
import Data.Set qualified as Set
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal

type TypeEnv = Map String CType

type FuncEnv = Map String FuncSig

data TypeError = TypeError {tePath :: Path, teMessage :: String}
  deriving (Eq, Show)

-- | The type of an expression as written (before array-to-pointer
-- conversion), computed without reading any 'exprType'.
inferType :: Target -> TypeEnv -> Expr -> Either TypeError CType
inferType t = inferTypeWith t Map.empty

inferTypeWith :: Target -> FuncEnv -> TypeEnv -> Expr -> Either TypeError CType
inferTypeWith t fenv env = infer t fenv env []

infer :: Target -> FuncEnv -> TypeEnv -> Path -> Expr -> Either TypeError CType
infer t fenv env path (Expr ty node) = case node of
  Var x -> case Map.lookup x env of
    Just ty -> Right ty
    Nothing -> case Map.lookup x fenv of
      Just (FuncSig ret ps _) -> Right (TFunPtr ret ps)
      Nothing -> bad ("unbound variable " ++ x)
  Lit s -> case literalTypeOf t s of
    Just (_, k) -> Right (TInt k)
    Nothing -> bad ("not an integer constant with a standard type: " ++ s)
  Unary op a -> do
    ta <- operand 0 a
    case (op, ta) of
      (LogNot, _) | isScalar ta -> Right (TInt KInt)
      (_, TInt k) -> Right (TInt (promote t k))
      _ -> bad ("unary " ++ unOpSymbol op ++ " on " ++ show ta)
  Binary op a b -> do
    ta <- operand 0 a
    tb <- operand 1 b
    binaryType op ta tb
  Cond c a b -> do
    tc <- operand 0 c
    unless (isScalar tc) (bad "?: condition is not scalar")
    ta <- operand 1 a
    tb <- operand 2 b
    case (ta, tb) of
      (TInt ka, TInt kb) -> Right (TInt (usualArith t ka kb))
      (TPtr _, TPtr _) | ta == tb -> Right ta
      (TFunPtr _ _, TFunPtr _ _) | ta == tb -> Right ta
      _ -> bad ("?: arms " ++ show ta ++ " and " ++ show tb)
  Cast tn a -> do
    ta <- operand 0 a
    either bad pure (checkTypeName tn)
    case (tnType tn, ta) of
      (TInt _, TInt _) -> Right (tnType tn)
      _ -> bad ("cast from " ++ show ta ++ " to " ++ show (tnType tn))
  Comma a b -> operand 0 a >> operand 1 b
  SizeofType tn -> either bad (const (Right sizeT)) (checkTypeName tn)
  SizeofExpr a -> do
    when (isBitFieldOperand a) (bad "sizeof applied to a bit-field")
    infer t fenv env (path ++ [0]) a >> Right sizeT
    where
      isBitFieldOperand (Expr _ (Member base field)) = case infer t fenv env (path ++ [0]) base of
        Right tb -> case fieldTypeOf (case decay tb of TPtr st -> st; st -> st) field of
          Just (TBitField _ _) -> True
          _ -> False
        Left _ -> False
      isBitFieldOperand _ = False
  Call f args -> case Map.lookup f fenv of
    Nothing -> bad ("unbound function " ++ f)
    Just (FuncSig ret ps _) -> do
      when (length args /= length ps) $
        bad ("call to " ++ f ++ ": expected " ++ show (length ps) ++ " args, got " ++ show (length args))
      zipWithM_ checkArg [0 ..] (zip args ps)
      Right ret
      where
        checkArg i (a, pty) = do
          ta <- operand i a
          case (ta, pty) of
            (TInt _, TInt _) -> Right ()
            (TPtr ek, TPtr pk) | ek == pk -> Right ()
            _ | ta == pty && isStructUnion ta -> Right ()
            _ -> bad ("call to " ++ f ++ " arg " ++ show i ++ ": cannot pass " ++ show ta ++ " to " ++ show pty)
  IndirectCall f args -> do
    tf <- operand 0 f
    case tf of
      TFunPtr ret ps -> do
        when (length args /= length ps) $
          bad ("indirect call: expected " ++ show (length ps) ++ " args, got " ++ show (length args))
        zipWithM_ checkArg [1 ..] (zip args ps)
        Right ret
      _ -> bad ("indirect call of non-function-pointer " ++ show tf)
    where
      checkArg i (a, pty) = do
        ta <- operand i a
        case (ta, pty) of
          (TInt _, TInt _) -> Right ()
          (TPtr ek, TPtr pk) | ek == pk -> Right ()
          _ | ta == pty && isStructUnion ta -> Right ()
          _ -> bad ("indirect call arg " ++ show i ++ ": cannot pass " ++ show ta ++ " to " ++ show pty)
  IncDec _ _ x -> case Map.lookup x env of
    Just (TInt k) -> Right (TInt k)
    Just ty -> bad ("++/-- on non-integer " ++ x ++ " of type " ++ show ty)
    Nothing -> bad ("unbound variable " ++ x)
  Assign x a -> do
    kx <- case Map.lookup x env of
      Just (TInt k) -> Right k
      Just ty -> bad ("assignment to non-integer " ++ x ++ " of type " ++ show ty)
      Nothing -> bad ("unbound variable " ++ x)
    ta <- operand 0 a
    case ta of
      TInt _ -> Right (TInt kx)
      _ -> bad ("assignment of non-integer " ++ show ta ++ " to " ++ x)
  CompoundAssign x op a -> do
    unless (isCompoundOp op) (bad ("invalid compound assignment op " ++ binOpSymbol op))
    kx <- case Map.lookup x env of
      Just (TInt k) -> Right k
      Just ty -> bad ("compound assignment to non-integer " ++ x ++ " of type " ++ show ty)
      Nothing -> bad ("unbound variable " ++ x)
    ta <- operand 0 a
    case ta of
      TInt _ -> Right (TInt kx)
      _ -> bad ("compound assignment of non-integer " ++ show ta ++ " to " ++ x)
  AddrOf a -> do
    ta <- infer t fenv env (path ++ [0]) a
    case exprNode a of
      Var x
        | Just (FuncSig ret ps _) <- Map.lookup x fenv, not (Map.member x env) -> Right (TFunPtr ret ps)
      Var _ -> Right (TPtr ta)
      Index _ _ _ -> Right (TPtr ta)
      Member base field
        | isBitFieldMember base field -> bad "address of bit-field"
        | otherwise -> Right (TPtr ta)
      Deref _ -> Right (TPtr ta)
      _ -> bad ("address of non-lvalue")
    where
      isBitFieldMember base field = case infer t fenv env (path ++ [0]) base of
        Right tb -> case fieldTypeOf (case tb of TPtr st -> st; st -> st) field of
          Just (TBitField _ _) -> True
          _ -> False
        Left _ -> False
  Deref a -> do
    ta <- operand 0 a
    case ta of
      TPtr ty@(TInt _) -> Right ty
      TPtr ty@(TStruct _) -> Right ty
      TPtr ty@(TUnion _) -> Right ty
      _ -> bad ("dereference of non-integer-pointer " ++ show ta)
  Member base field -> do
    tb <- infer t fenv env (path ++ [0]) base
    let sty = case tb of
          TPtr st -> st
          st -> st
    case (sty, fieldTypeOf sty field) of
      (TStruct _, Just fty) -> Right (memberValueType t fty)
      (TUnion _, Just fty) -> Right (memberValueType t fty)
      _ -> bad ("member " ++ field ++ " of " ++ show tb)
    where
      memberValueType _ (TBitField (TInt k) w) = TInt (bfPromotedKind t k w)
      memberValueType _ fty = fty
  InitList _ -> Right ty
  Index base dims idxs -> do
    ty0 <- infer t fenv env (path ++ [0]) base
    when (arrayDims ty0 /= dims || null dims) (bad ("subscript of " ++ show ty0 ++ " (expected dims " ++ show dims ++ ")"))
    when (length idxs > length dims) (bad "too many subscripts")
    tis <- zipWithM (\i idx -> operand (i + 1) idx) [0 ..] idxs
    forM_ tis $ \ti -> case ti of
      TInt _ -> Right ()
      _ -> bad ("non-integer array subscript " ++ show ti)
    Right (peelDims ty0 (length idxs))
  where
    bad msg = Left (TypeError path msg)
    peelDims ty0 0 = ty0
    peelDims (TArray e _) n | n > 0 = peelDims e (n - 1)
    peelDims ty0 _ = ty0
    operand i e = decay <$> infer t fenv env (path ++ [i]) e
    sizeT = TInt KULong
    isScalar = \case
      TInt _ -> True
      TPtr _ -> True
      TArray _ _ -> False
    binaryType op ta tb = case (ta, tb) of
      (TInt ka, TInt kb)
        | isShiftOp op -> Right (TInt (promote t ka))
        | isComparisonOp op || isLogicalOp op -> Right (TInt KInt)
        | otherwise -> Right (TInt (usualArith t ka kb))
      (TPtr _, TInt _) | op `elem` [Add, Sub] -> Right ta
      (TInt _, TPtr _) | op == Add -> Right tb
      (TPtr _, TPtr _)
        | ta == tb && op == Sub -> Right (TInt KLong) -- ptrdiff_t
        | ta == tb && isComparisonOp op -> Right (TInt KInt)
      _ | isLogicalOp op && isScalar ta && isScalar tb -> Right (TInt KInt)
      _ -> bad ("binary " ++ binOpSymbol op ++ " on " ++ show ta ++ " and " ++ show tb)

-- | The value of a constant expression built only from literals and
-- unary minus / subtraction of them (the shapes @constExpr@ produces), as
-- used for @case@ labels. Nothing for anything else.
constValueOf :: Target -> Expr -> Maybe Integer
constValueOf t (Expr _ node) = case node of
  Lit s -> fst <$> literalTypeOf t s
  Unary Neg a -> negate <$> constValueOf t a
  Unary Plus a -> constValueOf t a
  Binary Sub a b -> (-) <$> constValueOf t a <*> constValueOf t b
  Cast _ a -> constValueOf t a
  _ -> Nothing

-- | A type name must spell its base kind and be a complete object type.
checkTypeName :: TypeName -> Either String ()
checkTypeName (TypeName ws ty) = do
  case structBaseOf ty of
    Just sty -> checkStruct ws sty
    Nothing -> do
      case specifiersKind ws of
        Just k | k == baseKindOf ty -> Right ()
        _ -> Left ("specifiers " ++ unwords ws ++ " do not name the base of " ++ show ty)
      complete ty
  where
    structBaseOf = \case
      sty@(TStruct _) -> Just sty
      sty@(TUnion _) -> Just sty
      TPtr e -> structBaseOf e
      TArray e _ -> structBaseOf e
      TFunPtr r _ -> structBaseOf r
      _ -> Nothing
    checkStruct ws' sty =
      if ws' == [spellStructType sty]
        then complete sty
        else Left ("struct/union spelling does not match its type: " ++ show sty)
    complete = \case
      TArray e n -> when (n < 1) (Left "array of nonpositive size") >> complete e
      TPtr e -> complete e
      TBitField (TInt _) w -> when (w < 0) (Left "negative bit-field width")
      TBitField _ _ -> Left "bit-field of non-integer type"
      TFunPtr r ps -> complete r >> mapM_ complete ps
      TStruct fs -> checkFields fs
      TUnion fs -> checkFields fs
      _ -> Right ()
    checkFields fs = do
      when (null fs) (Left "empty struct/union")
      when (length (nub' (map fst fs)) /= length fs) (Left "duplicate field name")
      mapM_ (complete . snd) fs
    nub' = \case
      [] -> []
      (x : xs) -> x : nub' (filter (/= x) xs)

baseKindOf :: CType -> IntKind
baseKindOf = \case
  TInt k -> k
  TPtr ty -> baseKindOf ty
  TArray ty _ -> baseKindOf ty
  TFunPtr r _ -> baseKindOf r

-- | Check every node's annotation against the inferred type.
checkAnnotations :: Target -> TypeEnv -> Expr -> Either TypeError ()
checkAnnotations t = checkAnnotationsWith t Map.empty

checkAnnotationsWith :: Target -> FuncEnv -> TypeEnv -> Expr -> Either TypeError ()
checkAnnotationsWith t fenv env = go []
  where
    go path e = do
      ty <- infer t fenv env path e
      unless (ty == exprType e) $
        Left (TypeError path ("annotated " ++ show (exprType e) ++ " but is " ++ show ty))
      zipWithM_ (\i c -> go (path ++ [i]) c) [0 ..] (children e)

-- | Conservative C17 6.5p2 sequencing check: returns @(reads, writes, readsMem)@
-- for @e@, rejecting unsequenced modifications, unsequenced reads of modified
-- variables, and unsequenced pointer dereferences alongside modifications.
checkSequencing :: Expr -> Either String (Set String, Set String, Bool)
checkSequencing (Expr _ node) = case node of
  Var x -> Right (Set.singleton x, Set.empty, False)
  Lit _ -> Right (Set.empty, Set.empty, False)
  SizeofType _ -> Right (Set.empty, Set.empty, False)
  SizeofExpr a
    | hasSideEffect a -> Left "side effect inside sizeof operand"
    | otherwise -> Right (Set.empty, Set.empty, False)
  IncDec _ _ x -> Right (Set.singleton x, Set.singleton x, False)
  Assign x a -> do
    (ra, wa, rm) <- checkSequencing a
    unless (Set.null wa) (Left ("nested side effect in rhs of assignment to " ++ x))
    Right (ra, Set.singleton x, rm)
  CompoundAssign x _ a -> do
    (ra, wa, rm) <- checkSequencing a
    unless (Set.null wa) (Left ("nested side effect in rhs of compound assignment to " ++ x))
    Right (Set.insert x ra, Set.singleton x, rm)
  AddrOf a -> case exprNode a of
    Var _ -> Right (Set.empty, Set.empty, False)
    _ -> checkSequencing a
  InitList es -> do
    rws <- mapM checkSequencing es
    Right (Set.unions [r | (r, _, _) <- rws], Set.unions [w | (_, w, _) <- rws], any (\(_, _, rm) -> rm) rws)
  Member base _ -> do
    (r, w, _) <- checkSequencing base
    let derefBase = case decay (exprType base) of
          TPtr _ -> True
          _ -> False
    Right (r, w, derefBase)
  Deref a -> do
    (ra, wa, _) <- checkSequencing a
    Right (ra, wa, True)
  Index base _ idxs -> do
    (rb, wb, rmb) <- checkSequencing base
    rws <- mapM checkSequencing idxs
    Right (Set.union rb (Set.unions [r | (r, _, _) <- rws]), Set.union wb (Set.unions [w | (_, w, _) <- rws]), rmb || any (\(_, _, rm) -> rm) rws)
  Unary _ a -> checkSequencing a
  Cast _ a -> checkSequencing a
  Comma a b -> seqTwo a b
  Binary op a b | isLogicalOp op -> seqTwo a b
  Cond c a b -> do
    (rc, wc, rmc) <- checkSequencing c
    (ra, wa, rma) <- checkSequencing a
    (rb, wb, rmb) <- checkSequencing b
    Right (Set.unions [rc, ra, rb], Set.unions [wc, wa, wb], rmc || rma || rmb)
  Binary _ a b -> checkUnseq [a, b]
  IndirectCall f args -> do
    (r, w, rm) <- checkUnseq (f : args)
    let ptrVars = Set.fromList (concat [varsOf a | a <- args, isPointer (decay (exprType a))])
    Right (r, Set.union w ptrVars, rm)
  Call _ args -> do
    (r, w, rm) <- checkUnseq args
    -- A call may store through any pointer/array argument: model those
    -- arguments' variables as written, so unsequenced reads or writes of
    -- them (including other calls) are rejected.
    let ptrVars = Set.fromList (concat [varsOf a | a <- args, isPointer (decay (exprType a))])
    Right (r, Set.union w ptrVars, rm)
  where
    seqTwo a b = do
      (ra, wa, rma) <- checkSequencing a
      (rb, wb, rmb) <- checkSequencing b
      Right (Set.union ra rb, Set.union wa wb, rma || rmb)
    checkUnseq es = do
      rws <- mapM checkSequencing es
      let active = [w | (_, w, _) <- rws, not (Set.null w)]
      when (length active > 1) (Left "multiple unsequenced side-effecting operands")
      forM_ (zip [0 :: Int ..] rws) $ \(i, (_, wi, _)) ->
        unless (Set.null wi) $
          forM_ (zip [0 :: Int ..] rws) $ \(j, (rj, wj, rmj)) ->
            when (i /= j) $ do
              unless (Set.disjoint wi rj) (Left "unsequenced read and modification of same variable")
              unless (Set.disjoint wi wj) (Left "unsequenced modifications of same variable")
              when rmj (Left "unsequenced pointer dereference alongside modification")
      Right (Set.unions [r | (r, _, _) <- rws], Set.unions [w | (_, w, _) <- rws], any (\(_, _, rm) -> rm) rws)
