-- | The exact interpreter: evaluates an expression with unbounded 'Integer'
-- arithmetic, converting explicitly to each operation's C type, and reports
-- undefined behavior at the node that commits it.
--
-- It never reads the generator's 'exprType' annotations: each value's type
-- comes from the variable environment, the constant's spelling or a type
-- name, and is carried up with the value. Only the static operand of
-- @sizeof@ and an unevaluated @?:@ arm are typed via 'inferType'.
--
-- Unsequenced side effects (6.5p2) cannot occur: M0 expressions have no
-- side effects at all (no assignment, increment or call), so evaluation
-- order is unobservable and only short-circuiting matters.
module FuzzGen.Interp
  ( ValueEnv
  , UBKind (..)
  , Fault (..)
  , eval
  , evalTyped
  )
where

import Data.Bits (shiftR, xor, (.&.), (.|.))
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal
import FuzzGen.TypeCheck

type ValueEnv = Map String Integer

data UBKind
  = SignedOverflow
  | DivByZero
  | DivOverflow
  | ShiftCountNegative
  | ShiftCountTooLarge
  | ShiftOfNegative
  | ShiftOverflow
  deriving (Eq, Ord, Show, Enum, Bounded)

data Fault
  = UB Path UBKind
  | Unsupported Path String
  deriving (Eq, Show)

-- | The value of an integer expression, in range of its type.
eval :: Target -> TypeEnv -> ValueEnv -> Expr -> Either Fault Integer
eval t tenv venv e = fst <$> evalTyped t tenv venv e

-- | The value and its integer kind.
evalTyped :: Target -> TypeEnv -> ValueEnv -> Expr -> Either Fault (Integer, IntKind)
evalTyped t tenv venv = ev []
  where
    ev :: Path -> Expr -> Either Fault (Integer, IntKind)
    ev path (Expr _ node) = case node of
      Var x -> case (Map.lookup x tenv, Map.lookup x venv) of
        (Just (TInt k), Just v) -> Right (v, k)
        _ -> unsupported ("no integer value for " ++ x)
      Lit s -> maybe (unsupported ("bad constant " ++ s)) Right (literalTypeOf t s)
      Unary op a -> do
        (v, k) <- ev (path ++ [0]) a
        let p = promote t k
        case op of
          Plus -> Right (v, p)
          Neg -> arith p (negate v)
          BitNot -> Right (if isSigned t p then negate v - 1 else kindMax t p - v, p)
          LogNot -> Right (truth (v == 0))
      Binary LogAnd a b -> do
        (va, _) <- ev (path ++ [0]) a
        if va == 0
          then Right (truth False)
          else (\(vb, _) -> truth (vb /= 0)) <$> ev (path ++ [1]) b
      Binary LogOr a b -> do
        (va, _) <- ev (path ++ [0]) a
        if va /= 0
          then Right (truth True)
          else (\(vb, _) -> truth (vb /= 0)) <$> ev (path ++ [1]) b
      Binary op a b -> do
        (va, ka) <- ev (path ++ [0]) a
        (vb, kb) <- ev (path ++ [1]) b
        binary op va ka vb kb
      Cond c a b -> do
        (vc, _) <- ev (path ++ [0]) c
        ka <- staticKind 1 a
        kb <- staticKind 2 b
        let k = usualArith t ka kb
        (v, _) <- if vc /= 0 then ev (path ++ [1]) a else ev (path ++ [2]) b
        Right (convertTo t k v, k)
      Cast tn a -> do
        (v, _) <- ev (path ++ [0]) a
        case tnType tn of
          TInt k -> Right (convertTo t k v, k)
          ty -> unsupported ("cast to " ++ show ty)
      Comma a b -> ev (path ++ [0]) a >> ev (path ++ [1]) b
      SizeofType tn -> Right (sizeOf t (tnType tn), KULong)
      SizeofExpr a -> case inferType t tenv a of
        Right ty -> Right (sizeOf t ty, KULong)
        Left err -> unsupported (teMessage err)
      where
        unsupported msg = Left (Unsupported path msg)
        ub kind = Left (UB path kind)
        truth b = (if b then 1 else 0, KInt)
        staticKind i x = case decay <$> inferType t tenv x of
          Right (TInt k) -> Right k
          _ -> Left (Unsupported (path ++ [i]) "non-integer ?: arm")
        -- A signed result must be representable (6.5p5); unsigned wraps.
        arith k v
          | isSigned t k = if inRange t k v then Right (v, k) else ub SignedOverflow
          | otherwise = Right (convertTo t k v, k)
        binary op va ka vb kb
          | isShiftOp op = shift op (convertTo t pl va) pl (convertTo t (promote t kb) vb)
          | isComparisonOp op = Right (truth (compareOp op x y))
          | otherwise = case op of
              Add -> arith c (x + y)
              Sub -> arith c (x - y)
              Mul -> arith c (x * y)
              Div -> divide quot
              Mod -> divide rem
              BitAnd -> Right (convertTo t c (x .&. y), c)
              BitOr -> Right (convertTo t c (x .|. y), c)
              BitXor -> Right (convertTo t c (x `xor` y), c)
              _ -> unsupported ("operator " ++ binOpSymbol op)
          where
            c = usualArith t ka kb
            x = convertTo t c va
            y = convertTo t c vb
            pl = promote t ka
            -- C division truncates toward zero (6.5.5p6): quot/rem. If the
            -- quotient is unrepresentable both a/b and a%b are undefined.
            divide f
              | y == 0 = ub DivByZero
              | isSigned t c && not (inRange t c (x `quot` y)) = ub DivOverflow
              | otherwise = Right (f x y, c)
        -- 6.5.7: the count must be in [0, width of the promoted left
        -- operand). Left shift of a signed value must be of a nonnegative
        -- value whose product with 2^n is representable. Right shift of a
        -- negative value is implementation-defined; gcc shifts
        -- arithmetically (floor division by 2^n, which shiftR is).
        shift op x k n
          | n < 0 = ub ShiftCountNegative
          | n >= toInteger (intBits t k) = ub ShiftCountTooLarge
          | op == Shr = Right (x `shiftR` fromInteger n, k)
          | not (isSigned t k) = Right (convertTo t k (x * 2 ^ n), k)
          | x < 0 = ub ShiftOfNegative
          | x * 2 ^ n > kindMax t k = ub ShiftOverflow
          | otherwise = Right (x * 2 ^ n, k)
        compareOp op x y = case op of
          Lt -> x < y
          Gt -> x > y
          Le -> x <= y
          Ge -> x >= y
          Eq -> x == y
          _ -> x /= y
