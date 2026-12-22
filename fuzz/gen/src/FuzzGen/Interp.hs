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
  , FuncMap
  , UBKind (..)
  , Fault (..)
  , valueEnvOf
  , eval
  , evalWith
  , evalTyped
  , evalTypedWith
  , evalStateWith
  , evalStmtsWith
  )
where

import Control.Monad (foldM, unless, when)
import Data.Bifunctor (first)
import Data.Bits (shiftR, xor, (.&.), (.|.))
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal
import FuzzGen.TypeCheck

type ValueEnv = Map String Integer

type FuncMap = Map String FuncDef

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
  | UBInFunc String FuncLoc Path UBKind
  | Unsupported Path String
  deriving (Eq, Show)

-- | Variable values: each initializer evaluated and converted to the
-- variable's type (6.7.10, as by assignment).
valueEnvOf :: Target -> [VarDecl] -> Either String ValueEnv
valueEnvOf t vs = Map.fromList . concat <$> mapM one vs
  where
    one (VarDecl x (TypeName _ (TInt k)) (Just e) _) = case eval t Map.empty Map.empty e of
      Right v -> Right [(x, convertTo t k v)]
      Left f -> Left ("initializer of " ++ x ++ ": " ++ show f)
    one _ = Right []

-- | The value of an integer expression, in range of its type.
eval :: Target -> TypeEnv -> ValueEnv -> Expr -> Either Fault Integer
eval t = evalWith t Map.empty

evalWith :: Target -> FuncMap -> TypeEnv -> ValueEnv -> Expr -> Either Fault Integer
evalWith t fenv tenv venv e = (\(v, _, _) -> v) <$> evalStateWith t fenv tenv venv e

-- | The value and its integer kind.
evalTyped :: Target -> TypeEnv -> ValueEnv -> Expr -> Either Fault (Integer, IntKind)
evalTyped t = evalTypedWith t Map.empty

evalTypedWith :: Target -> FuncMap -> TypeEnv -> ValueEnv -> Expr -> Either Fault (Integer, IntKind)
evalTypedWith t fenv tenv venv e = (\(v, k, _) -> (v, k)) <$> evalStateWith t fenv tenv venv e

evalStateWith :: Target -> FuncMap -> TypeEnv -> ValueEnv -> Expr -> Either Fault (Integer, IntKind, ValueEnv)
evalStateWith t = evalTypedFuel t 64

evalTypedFuel ::
  Target ->
  Int ->
  FuncMap ->
  TypeEnv ->
  ValueEnv ->
  Expr ->
  Either Fault (Integer, IntKind, ValueEnv)
evalTypedFuel t fuel fenv tenv = ev []
  where
    fsigs = Map.map funcSig fenv
    ev :: Path -> ValueEnv -> Expr -> Either Fault (Integer, IntKind, ValueEnv)
    ev path venv (Expr _ node) = case node of
      Var x -> case (Map.lookup x tenv, Map.lookup x venv) of
        (Just (TInt k), Just v) -> Right (v, k, venv)
        _ -> unsupported ("no integer value for " ++ x)
      Lit s -> case literalTypeOf t s of
        Just (v, k) -> Right (v, k, venv)
        Nothing -> unsupported ("bad constant " ++ s)
      Unary op a -> do
        (v, k, venv1) <- ev (path ++ [0]) venv a
        let p = promote t k
        (res, rk) <- case op of
          Plus -> Right (v, p)
          Neg -> arith p (negate v)
          BitNot -> Right (if isSigned t p then negate v - 1 else kindMax t p - v, p)
          LogNot -> Right (truth (v == 0))
        Right (res, rk, venv1)
      Binary LogAnd a b -> do
        (va, _, venv1) <- ev (path ++ [0]) venv a
        if va == 0
          then Right (0, KInt, venv1)
          else (\(vb, _, venv2) -> (if vb /= 0 then 1 else 0, KInt, venv2)) <$> ev (path ++ [1]) venv1 b
      Binary LogOr a b -> do
        (va, _, venv1) <- ev (path ++ [0]) venv a
        if va /= 0
          then Right (1, KInt, venv1)
          else (\(vb, _, venv2) -> (if vb /= 0 then 1 else 0, KInt, venv2)) <$> ev (path ++ [1]) venv1 b
      Binary op a b -> do
        (va, ka, venv1) <- ev (path ++ [0]) venv a
        (vb, kb, venv2) <- ev (path ++ [1]) venv1 b
        (res, rk) <- binary op va ka vb kb
        Right (res, rk, venv2)
      Cond c a b -> do
        (vc, _, venv1) <- ev (path ++ [0]) venv c
        ka <- staticKind 1 a
        kb <- staticKind 2 b
        let k = usualArith t ka kb
        (v, _, venv2) <- if vc /= 0 then ev (path ++ [1]) venv1 a else ev (path ++ [2]) venv1 b
        Right (convertTo t k v, k, venv2)
      Cast tn a -> do
        (v, _, venv1) <- ev (path ++ [0]) venv a
        case tnType tn of
          TInt k -> Right (convertTo t k v, k, venv1)
          ty -> unsupported ("cast to " ++ show ty)
      Comma a b -> do
        (_, _, venv1) <- ev (path ++ [0]) venv a
        ev (path ++ [1]) venv1 b
      SizeofType tn -> Right (sizeOf t (tnType tn), KULong, venv)
      SizeofExpr a -> case inferTypeWith t fsigs tenv a of
        Right ty -> Right (sizeOf t ty, KULong, venv)
        Left err -> unsupported (teMessage err)
      Call fname args -> do
        when (fuel <= 0) (unsupported ("call depth limit exceeded at " ++ fname))
        fn <- maybe (unsupported ("unbound function " ++ fname)) Right (Map.lookup fname fenv)
        when (length args /= length (fnParams fn)) (unsupported ("arity mismatch in call to " ++ fname))
        (venv1, revVals) <-
          foldM
            ( \(ve, vs) (i, a) -> do
                (v, _, ve') <- ev (path ++ [i]) ve a
                Right (ve', v : vs)
            )
            (venv, [])
            (zip [0 ..] args)
        (rv, rk) <- evalFunc t (fuel - 1) fenv fn (reverse revVals)
        Right (rv, rk, venv1)
      IncDec fix op x -> case (Map.lookup x tenv, Map.lookup x venv) of
        (Just (TInt kx), Just vx) -> do
          let bop = if op == Inc then Add else Sub
          (res, _) <- binary bop vx kx 1 KInt
          let newV = convertTo t kx res
              venv1 = Map.insert x newV venv
              outV = if fix == Pre then newV else vx
          Right (outV, kx, venv1)
        _ -> unsupported ("++/-- on non-integer " ++ x)
      Assign x a -> case Map.lookup x tenv of
        Just (TInt kx) -> do
          (va, _, venv1) <- ev (path ++ [0]) venv a
          let newV = convertTo t kx va
          Right (newV, kx, Map.insert x newV venv1)
        _ -> unsupported ("assignment to non-integer " ++ x)
      CompoundAssign x op a -> do
        unless (isCompoundOp op) (unsupported ("bad compound op " ++ binOpSymbol op))
        case (Map.lookup x tenv, Map.lookup x venv) of
          (Just (TInt kx), Just vx) -> do
            (va, ka, venv1) <- ev (path ++ [0]) venv a
            (res, _) <- binary op vx kx va ka
            let newV = convertTo t kx res
            Right (newV, kx, Map.insert x newV venv1)
          _ -> unsupported ("compound assignment to non-integer " ++ x)
      where
        unsupported msg = Left (Unsupported path msg)
        ub kind = Left (UB path kind)
        truth b = (if b then 1 else 0, KInt)
        staticKind i x = case decay <$> inferTypeWith t fsigs tenv x of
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

evalFunc :: Target -> Int -> FuncMap -> FuncDef -> [Integer] -> Either Fault (Integer, IntKind)
evalFunc t fuel fenv fn argVals = do
  let paramEnv = [(p, tnType tn) | (p, tn) <- fnParams fn]
      varEnv = [(vdName v, tnType (vdTypeName v)) | v <- fnVars fn]
      tenv' = Map.fromList (paramEnv ++ varEnv)
      paramVals = Map.fromList [(p, convertTo t k v) | ((p, TypeName _ (TInt k)), v) <- zip (fnParams fn) argVals]
  initVals <- either (Left . Unsupported []) Right (valueEnvOf t (fnVars fn))
  let venv0 = Map.union initVals paramVals
  (venv1, _) <- evalStmtsFuel t fuel fenv tenv' venv0 (Just (fnName fn)) (fnBody fn)
  (rv, _, _) <-
    first (wrapRet (fnName fn)) $
      evalTypedFuel t fuel fenv tenv' venv1 (fnReturn fn)
  case tnType (fnRet fn) of
    TInt rk -> Right (convertTo t rk rv, rk)
    ty -> Left (Unsupported [] ("non-integer return type " ++ show ty))
  where
    wrapRet name = \case
      UB p k -> UBInFunc name LocReturn p k
      err -> err

evalStmtsWith ::
  Target ->
  FuncMap ->
  TypeEnv ->
  ValueEnv ->
  [Stmt] ->
  Either String (ValueEnv, [Integer])
evalStmtsWith t fenv tenv venv ss =
  first show (evalStmtsFuel t 64 fenv tenv venv Nothing ss)

evalStmtsFuel ::
  Target ->
  Int ->
  FuncMap ->
  TypeEnv ->
  ValueEnv ->
  Maybe String ->
  [Stmt] ->
  Either Fault (ValueEnv, [Integer])
evalStmtsFuel t fuel fenv tenv venv0 mfn ss0 = go [] venv0 (zip [0 ..] ss0)
  where
    wrapS f = \case
      UBInFunc fn (LocBody sp) p k | Just fn == mfn -> UBInFunc fn (LocBody (f sp)) p k
      err -> err
    wrapE sp = \case
      UB p k -> maybe (UB p k) (\fn -> UBInFunc fn (LocBody sp) p k) mfn
      err -> err
    evalE sp te ve e = first (wrapE sp) (evalTypedFuel t fuel fenv te ve e)
    go acc venv [] = Right (venv, reverse acc)
    go acc venv ((i, s) : ss) = case s of
      SPrint e -> do
        (v, _, venv1) <- evalE (AtStmt i SubExpr) tenv venv e
        go (convertTo t KULLong v : acc) venv1 ss
      SAssign x e -> case Map.lookup x tenv of
        Just (TInt k) -> do
          (v, _, venv1) <- evalE (AtStmt i SubExpr) tenv venv e
          go acc (Map.insert x (convertTo t k v) venv1) ss
        _ -> Left (Unsupported [] ("assignment to non-integer " ++ x))
      SIf c ts es -> do
        (vc, _, venv1) <- evalE (AtStmt i SubCond) tenv venv c
        let (branch, mkSub) = if vc /= 0 then (ts, SubThen) else (es, SubElse)
        (venv2, out) <- first (wrapS (AtStmt i . mkSub)) (evalStmtsFuel t fuel fenv tenv venv1 mfn branch)
        go (reverse out ++ acc) venv2 ss
      SFor iv n body -> do
        let tenv' = Map.insert iv (TInt KInt) tenv
            step (v0, o0) iter = do
              (v1, o1) <-
                first (wrapS (AtStmt i . SubLoop)) $
                  evalStmtsFuel t fuel fenv tenv' (Map.insert iv (toInteger iter) v0) mfn body
              Right (Map.delete iv v1, reverse o1 ++ o0)
        (venv', acc') <- foldM step (venv, acc) [0 .. n - 1]
        go acc' venv' ss
