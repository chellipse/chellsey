-- | YARPGen-style UB repair. When the interpreter reports UB at a node, the
-- node is rewritten and the expression re-evaluated, escalating per node:
--
-- * level 1: a value-directed local rewrite (@a+b@ to @a-b@, a shift count
--   moved into range by a computed constant, ...), which keeps the
--   expression interesting but may still be UB;
-- * level 2: an unconditionally UB-free form (wraparound through the
--   unsigned type, a masked shift count, a guarded division). The test
--   suite verifies these forms exhaustively at 8-bit width.
--
-- A repair only ever replaces the node that committed UB. Its operands
-- were evaluated (without UB) before it, so their values are known.
module FuzzGen.Repair
  ( RepairEvent (..)
  , level1
  , level2
  , wrapIndexSafe
  , repairExpr
  , repairExprWith
  , repairFuncNode
  )
where

import Data.Map.Strict qualified as Map
import FuzzGen.Build
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Interp
import FuzzGen.TypeCheck
import Test.QuickCheck (Gen, choose)

data RepairEvent = RepairEvent {reLevel :: Int, reKind :: UBKind}
  deriving (Eq, Ord, Show)

-- | A value-directed rewrite of a node that committed @kind@, given a way to
-- evaluate its (UB-free) operands. Nothing when level 1 has no rewrite.
level1 :: Target -> (Expr -> Maybe (Integer, IntKind)) -> UBKind -> Expr -> Maybe Expr
level1 t valueOf kind (Expr ty node) = case (kind, node) of
  (SignedOverflow, Binary Add a b) -> Just (Expr ty (Binary Sub a b))
  (SignedOverflow, Binary Sub a b) -> Just (Expr ty (Binary Add a b))
  (SignedOverflow, Binary Mul a b) -> do
    TInt c <- Just ty
    (va, _) <- valueOf a
    (vb, _) <- valueOf b
    let x = convertTo t c va
        y = convertTo t c vb
    pure $
      if y /= 0 && not (x == kindMin t c && y == -1)
        then Expr ty (Binary Div a b)
        else Expr ty (Binary Sub a b)
  (SignedOverflow, Unary Neg a) -> Just (Expr ty (Unary BitNot a))
  (DivByZero, Binary op a b) | op `elem` [Div, Mod] -> Just (Expr ty (Binary Mul a b))
  (DivOverflow, Binary op a b) | op `elem` [Div, Mod] -> Just (Expr ty (Binary Sub a b))
  (_, Binary op a b) | kind `elem` [ShiftCountNegative, ShiftCountTooLarge] -> do
    TInt pl <- Just ty
    b' <- adjustShiftCount t valueOf pl b
    pure (Expr ty (Binary op a b'))
  (_, Binary Shl a b) | kind `elem` [ShiftOfNegative, ShiftOverflow] -> Just (Expr ty (Binary Shr a b))
  (SignedOverflow, IncDec fix Inc x) -> Just (Expr ty (IncDec fix Dec x))
  (SignedOverflow, IncDec fix Dec x) -> Just (Expr ty (IncDec fix Inc x))
  (SignedOverflow, CompoundAssign x Add a) -> Just (Expr ty (CompoundAssign x Sub a))
  (SignedOverflow, CompoundAssign x Sub a) -> Just (Expr ty (CompoundAssign x Add a))
  (SignedOverflow, CompoundAssign x Mul a) -> do
    TInt kx <- Just ty
    (vx, _) <- valueOf (Expr ty (Var x))
    (va, ka) <- valueOf a
    let c = usualArith t kx ka
        lx = convertTo t c vx
        ly = convertTo t c va
    pure $
      if ly /= 0 && not (lx == kindMin t c && ly == -1)
        then Expr ty (CompoundAssign x Div a)
        else Expr ty (CompoundAssign x Sub a)
  (DivByZero, CompoundAssign x op a) | op `elem` [Div, Mod] -> Just (Expr ty (CompoundAssign x Mul a))
  (DivOverflow, CompoundAssign x op a) | op `elem` [Div, Mod] -> Just (Expr ty (CompoundAssign x Sub a))
  (_, CompoundAssign x op a) | isShiftOp op && kind `elem` [ShiftCountNegative, ShiftCountTooLarge] -> do
    TInt kx <- Just ty
    a' <- adjustShiftCount t valueOf (promote t kx) a
    pure (Expr ty (CompoundAssign x op a'))
  (_, CompoundAssign x Shl a)
    | kind `elem` [ShiftOfNegative, ShiftOverflow] ->
        Just (Expr ty (CompoundAssign x Shr a))
  _ -> Nothing

adjustShiftCount :: Target -> (Expr -> Maybe (Integer, IntKind)) -> IntKind -> Expr -> Maybe Expr
adjustShiftCount t valueOf pl b = do
  (vb, kb) <- valueOf b
  let pr = promote t kb
      n = convertTo t pr vb
      r = n `mod` toInteger (intBits t pl)
      amount = abs (n - r)
      ok = [k | k <- [pr, KLong, KLLong, KULLong], inRange t k amount]
  k <- case ok of
    k : _ -> Just k
    [] -> Nothing
  pure (binary t (if n > r then Sub else Add) b (constExpr t k amount))

-- | The unconditionally safe form of a node, whatever its operand values.
level2 :: Target -> Expr -> Maybe Expr
level2 t e@(Expr ty node) = case (ty, node) of
  -- (T)((unsigned T)a OP (unsigned T)b): unsigned arithmetic wraps, and the
  -- conversion back is gcc's modular one.
  (TInt c, Binary op a b)
    | op `elem` [Add, Sub, Mul] && isSigned t c ->
        let u = unsignedOf c
         in Just (castExpr c (binary t op (castExpr u a) (castExpr u b)))
  (TInt p, Unary Neg a)
    | isSigned t p -> Just (castExpr p (unary t Neg (castExpr (unsignedOf p) a)))
  (TInt c, Binary op a b)
    | op `elem` [Div, Mod] ->
        Just $
          if hasSideEffect a || hasSideEffect b
            then Expr ty (Binary BitXor a b)
            else guardedDivision t c op a b
  -- The count is masked to [0, W-1]; a signed left shift goes through the
  -- unsigned type.
  (TInt pl, Binary op a b) | isShiftOp op -> do
    let n = binary t BitAnd b (lit t KInt (toInteger (intBits t pl) - 1))
    pure $
      if op == Shl && isSigned t pl
        then castExpr pl (binary t Shl (castExpr (unsignedOf pl) a) n)
        else Expr ty (Binary op a n)
  -- Guard signed ++/-- against overflowing at MAX/MIN.
  (TInt k, IncDec _ op x)
    | isSigned t k && promote t k == k ->
        let bound = if op == Inc then kindMax t k else kindMin t k
            vx = Expr ty (Var x)
         in Just (cond t (binary t Eq vx (constExpr t k bound)) vx e)
  (TInt kx, CompoundAssign x op a) ->
    let vx = Expr ty (Var x)
        c = usualArith t kx (valueKind a)
        pl = promote t kx
     in case op of
          _
            | op `elem` [Add, Sub, Mul] && isSigned t c ->
                let u = unsignedOf c
                 in Just (Expr ty (Assign x (castExpr c (binary t op (castExpr u vx) (castExpr u a)))))
          _
            | op `elem` [Div, Mod] ->
                Just (Expr ty (Assign x (guardedDivision t c op vx a)))
          _
            | isShiftOp op ->
                let n = binary t BitAnd a (lit t KInt (toInteger (intBits t pl) - 1))
                 in Just $
                      if op == Shl && isSigned t pl
                        then Expr ty (Assign x (castExpr pl (binary t Shl (castExpr (unsignedOf pl) vx) n)))
                        else Expr ty (CompoundAssign x op n)
          _ -> Nothing
  (_, Index base dims idxs)
    | not (null dims) && length idxs <= length dims ->
        Just (Expr ty (Index base dims (zipWith (wrapIndexSafe t) dims idxs)))
  _ -> Nothing

wrapIndexSafe :: Target -> Integer -> Expr -> Expr
wrapIndexSafe t len idx = binary t Mod (castExpr KULLong idx) (constExpr t KULLong len)

-- | @b == 0 ? a : (a == MIN && b == -1) ? a : a OP b@, with both operands
-- first converted to the common type.
guardedDivision :: Target -> IntKind -> BinOp -> Expr -> Expr -> Expr
guardedDivision t c op a b =
  cond t (binary t Eq b' (constExpr t c 0)) a' $
    if isSigned t c
      then cond t minByMinusOne a' (binary t op a' b')
      else binary t op a' b'
  where
    a' = castIfNeeded c a
    b' = castIfNeeded c b
    minByMinusOne =
      binary
        t
        LogAnd
        (binary t Eq a' (constExpr t c (kindMin t c)))
        (binary t Eq b' (constExpr t c (-1)))

-- | Apply level-2 repair to a node inside a helper function in 'FuncMap'.
repairFuncNode :: Target -> FuncMap -> String -> FuncLoc -> Path -> UBKind -> Either String FuncMap
repairFuncNode t fenv fname loc path kind = case Map.lookup fname fenv of
  Nothing -> Left ("repair: unknown function " ++ fname)
  Just fn -> case level2 t =<< subexprAtFunc loc path fn of
    Just n' -> Right (Map.insert fname (modifyAtFunc loc path (const n') fn) fenv)
    Nothing -> Left ("no level-2 repair in " ++ fname ++ " for " ++ show kind ++ " at " ++ show (loc, path))

-- | Repair until the expression evaluates without UB. Each UB at a node
-- escalates that node's level; with probability @skip@ a repair goes
-- straight to level 2 (so the calibration exercises those forms too).
repairExpr ::
  Target ->
  TypeEnv ->
  ValueEnv ->
  Double ->
  Expr ->
  Gen (Either String (Expr, [RepairEvent]))
repairExpr t tenv venv skip e =
  fmap (\(e', _, evs) -> (e', evs)) <$> repairExprWith t Map.empty tenv (Map.map MVInt venv) skip e

repairExprWith ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  Double ->
  Expr ->
  Gen (Either String (Expr, FuncMap, [RepairEvent]))
repairExprWith t fenv0 tenv venv skip = go (0 :: Int) Map.empty [] fenv0
  where
    go iter attempts events fenv e
      | iter > 300 = pure (Left "UB repair did not converge")
      | otherwise = case evalWith t fenv tenv venv e of
          Right _ -> pure (Right (e, fenv, reverse events))
          Left (Unsupported p msg) -> pure (Left ("interpreter: " ++ msg ++ " at " ++ show p))
          Left (UBInFunc fname loc p kind) -> case repairFuncNode t fenv fname loc p kind of
            Right fenv' -> go (iter + 1) attempts (RepairEvent 2 kind : events) fenv' e
            Left err -> pure (Left err)
          Left (UB p kind) -> do
            roll <- choose (0, 1)
            let valueOf x = either (const Nothing) Just (evalTypedWith t fenv tenv venv x)
                tries = Map.findWithDefault (0 :: Int) p attempts
                firstTry = tries == 0 && roll >= skip
                l1 = if firstTry then level1 t valueOf kind =<< subexprAt p e else Nothing
                next lvl n' =
                  go
                    (iter + 1)
                    (Map.insertWith (+) p 1 attempts)
                    (RepairEvent lvl kind : events)
                    fenv
                    (modifyAt p (const n') e)
            case (l1, level2 t =<< subexprAt p e) of
              (Just n', _) -> next 1 n'
              (Nothing, Just n') -> next 2 n'
              (Nothing, Nothing) -> pure (Left ("no repair for " ++ show kind ++ " at " ++ show p))
