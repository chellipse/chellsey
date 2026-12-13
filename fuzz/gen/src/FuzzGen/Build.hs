-- | Typed node builders for the UB repairs and the minimizer: each computes
-- its node's type through the C model. (The generator does not use these:
-- it annotates the type it was asked for, so the type checker can catch a
-- generator that picks operands of the wrong types.)
module FuzzGen.Build
  ( lit
  , constExpr
  , castExpr
  , castIfNeeded
  , unary
  , binary
  , cond
  , valueKind
  )
where

import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal

-- | The integer kind of an expression's value (after array decay).
valueKind :: Expr -> IntKind
valueKind e = case decay (exprType e) of
  TInt k -> k
  ty -> error ("valueKind: not an integer: " ++ show ty)

-- | A plain decimal constant of the given literal kind (int and up).
lit :: Target -> IntKind -> Integer -> Expr
lit t k v = case literalKind t Decimal suf v of
  Just k' | k' == k -> Expr (TInt k) (Lit (spellLiteral plainStyle Decimal suf v))
  _ -> error ("lit: " ++ show v ++ " is not a " ++ show k ++ " constant")
  where
    suf = case k of
      KInt -> Suffix False NoLong
      KUInt -> Suffix True NoLong
      KLong -> Suffix False Long
      KULong -> Suffix True Long
      KLLong -> Suffix False LongLong
      KULLong -> Suffix True LongLong
      _ -> error ("lit: no constant has kind " ++ show k)

-- | An expression of exactly kind @k@ whose value is @v@ (in range of @k@).
constExpr :: Target -> IntKind -> Integer -> Expr
constExpr t k v
  | not (inRange t k v) = error ("constExpr: " ++ show v ++ " out of range of " ++ show k)
  | not (isLiteralKind k) = castExpr k (constExpr t (promote t k) v)
  | v >= 0 = lit t k v
  | v == kindMin t k = binary t Sub (unary t Neg (lit t k (kindMax t k))) (lit t k 1)
  | otherwise = unary t Neg (lit t k (negate v))

castExpr :: IntKind -> Expr -> Expr
castExpr k e = Expr (TInt k) (Cast (typeName (TInt k)) e)

castIfNeeded :: IntKind -> Expr -> Expr
castIfNeeded k e
  | decay (exprType e) == TInt k = e
  | otherwise = castExpr k e

unary :: Target -> UnOp -> Expr -> Expr
unary t op a = Expr (TInt ty) (Unary op a)
  where
    ty = if op == LogNot then KInt else promote t (valueKind a)

binary :: Target -> BinOp -> Expr -> Expr -> Expr
binary t op a b = Expr (TInt ty) (Binary op a b)
  where
    ty
      | isShiftOp op = promote t (valueKind a)
      | isComparisonOp op || isLogicalOp op = KInt
      | otherwise = usualArith t (valueKind a) (valueKind b)

cond :: Target -> Expr -> Expr -> Expr -> Expr
cond t c a b = Expr (TInt (usualArith t (valueKind a) (valueKind b))) (Cond c a b)
