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
  , MemVal (..)
  , MemEnv
  , EvalVal (..)
  , FuncMap
  , UBKind (..)
  , Fault (..)
  , memEnvOf
  , memEnvOfWith
  , memEnvOfGlobals
  , valueEnvOf
  , eval
  , evalWith
  , evalTyped
  , evalTypedWith
  , evalStateWith
  , evalValStateWith
  , evalStmtsWith
  , Control (..)
  , evalStmtsFuel
  )
where

import Control.Monad (foldM, unless, when)
import Data.Bifunctor (first)
import Data.Bits (shiftR, xor, (.&.), (.|.))
import Data.List (findIndex, sort)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal
import FuzzGen.TypeCheck

type ValueEnv = Map String Integer

-- | Runtime storage for local objects: scalar integers, pointers to local
-- objects (object name + byte offset), fixed-size integer arrays (element
-- map), and byte-addressed objects for structs/unions/arrays of them
-- (sparse byte map; absent bytes are uninitialized).
data MemVal
  = MVInt Integer
  | MVPtr String Integer
  | MVArr (Map Integer Integer) Integer
  | MVBytes (Map Integer Integer) Integer
  deriving (Eq, Show)

type MemEnv = Map String MemVal

data EvalVal
  = EVInt Integer IntKind
  | EVPtr String Integer CType
  | EVBytes (Map Integer Integer) CType
  deriving (Eq, Show)

type FuncMap = Map String FuncDef

data UBKind
  = SignedOverflow
  | DivByZero
  | DivOverflow
  | ShiftCountNegative
  | ShiftCountTooLarge
  | ShiftOfNegative
  | ShiftOverflow
  | IndexOutOfBounds
  | PtrOutOfBounds
  deriving (Eq, Ord, Show, Enum, Bounded)

data Fault
  = UB Path UBKind
  | UBInFunc String FuncLoc Path UBKind
  | Unsupported Path String
  deriving (Eq, Show)

-- | Object storage for a list of local declarations, evaluated in order so
-- pointer initializers (&x, arr) can reference earlier locals. An
-- uninitialized array's elements are absent: reading one is reported
-- unsupported, so generation cannot silently rely on a zero.
memEnvOf :: Target -> [VarDecl] -> Either String MemEnv
memEnvOf t vs = snd <$> memEnvOfWith t Map.empty Map.empty vs

-- | Like 'memEnvOf', over a base environment (globals, parameters), and
-- threading it so later initializers may reference earlier declarations.
memEnvOfWith :: Target -> TypeEnv -> MemEnv -> [VarDecl] -> Either String (TypeEnv, MemEnv)
memEnvOfWith t te0 mem0 vs = foldM step (te0, mem0) vs
  where
    step (te, mem) (VarDecl x (TypeName _ ty) ini _) = case (ty, ini) of
      (TInt k, Just e) -> case evalValFuel t 64 Map.empty te mem e of
        Right (EVInt v _, mem') -> Right (Map.insert x ty te, Map.insert x (MVInt (convertTo t k v)) mem')
        Right _ -> Left ("non-integer initializer for " ++ x)
        Left f -> Left ("initializer of " ++ x ++ ": " ++ show f)
      (TArray _ _, Nothing)
        | Just _ <- baseKindOfC ty ->
            Right (Map.insert x ty te, Map.insert x (MVArr Map.empty (arrayTotal ty)) mem)
        | otherwise ->
            Right (Map.insert x ty te, Map.insert x (MVBytes Map.empty (sizeOf t ty)) mem)
      (TStruct _, Nothing) ->
        Right (Map.insert x ty te, Map.insert x (MVBytes Map.empty (sizeOf t ty)) mem)
      (TUnion _, Nothing) ->
        Right (Map.insert x ty te, Map.insert x (MVBytes Map.empty (sizeOf t ty)) mem)
      (TFunPtr _ _, Just (Expr _ (AddrOf (Expr _ (Var f))))) ->
        Right (Map.insert x ty te, Map.insert x (MVPtr f 0) mem)
      (TFunPtr _ _, Just (Expr _ (Var f))) ->
        Right (Map.insert x ty te, Map.insert x (MVPtr f 0) mem)
      (TPtr _, Just e) -> case evalValFuel t 64 Map.empty te mem e of
        Right (EVPtr obj off _, mem') -> Right (Map.insert x ty te, Map.insert x (MVPtr obj off) mem')
        Right _ -> Left ("non-pointer initializer for " ++ x)
        Left f -> Left ("initializer of " ++ x ++ ": " ++ show f)
      (ty, Just e@(Expr _ (InitList elems)))
        | Just ek <- baseKindOfC ty, TArray _ _ <- ty -> do
            vals <- mapM (evalScalarInit t te mem) (flattenInit elems)
            if length vals > fromIntegral (arrayTotal ty)
              then Left ("too many initializers for " ++ x)
              else Right (Map.insert x ty te, Map.insert x (MVArr (Map.fromList (zip [0 ..] (map (convertTo t ek) vals))) (arrayTotal ty)) mem)
        | otherwise -> do
            let total = sizeOf t ty
                zeros = Map.fromList [(i, 0) | i <- [0 .. total - 1]]
            bytes <- encodeInit t te mem ty e 0 zeros
            Right (Map.insert x ty te, Map.insert x (MVBytes bytes total) mem)
      _ -> Right (Map.insert x ty te, mem)

-- | Object storage for globals: static storage duration, so arrays are
-- zero-initialized. Scalars are generated with literal initializers.
memEnvOfGlobals :: Target -> [VarDecl] -> Either String MemEnv
memEnvOfGlobals t vs = snd <$> foldM step (Map.empty, Map.empty) vs
  where
    step (te, mem) vd@(VarDecl x (TypeName _ ty) ini _)
      | isBytesTy ty
      , Nothing <- ini =
          let total = sizeOf t ty
              zeros = Map.fromList [(i, 0) | i <- [0 .. total - 1]]
           in Right (Map.insert x ty te, Map.insert x (MVBytes zeros total) mem)
      | TArray _ _ <- ty
      , Nothing <- ini =
          let total = arrayTotal ty
              zeros = Map.fromList [(i, 0) | i <- [0 .. total - 1]]
           in Right (Map.insert x ty te, Map.insert x (MVArr zeros total) mem)
      | otherwise = case memEnvOfWith t te mem [vd] of
          Right (te', mem') -> Right (te', mem')
          Left err -> Left err
    isBytesTy = \case
      TStruct _ -> True
      TUnion _ -> True
      TArray e _ -> isBytesTy e
      _ -> False

-- | Evaluate one scalar static-initializer element in the environment of
-- the declarations so far.
evalScalarInit :: Target -> TypeEnv -> MemEnv -> Expr -> Either String Integer
evalScalarInit t te mem e = case evalValFuel t 64 Map.empty te mem e of
  Right (EVInt v _, _) -> Right v
  Right _ -> Left "non-integer static initializer element"
  Left f -> Left ("static initializer element: " ++ show f)

flattenInit :: [Expr] -> [Expr]
flattenInit = concatMap (\case
  Expr _ (InitList es) -> flattenInit es
  e -> [e])

-- | Encode a static initializer into a zeroed byte map at an absolute bit
-- position: scalars are stored little-endian, bit-fields are set bit by
-- bit (truncated to their width), aggregates recurse by SysV layout.
-- Short lists leave the remaining bytes zero, as C requires.
encodeInit :: Target -> TypeEnv -> MemEnv -> CType -> Expr -> Integer -> Map Integer Integer -> Either String (Map Integer Integer)
encodeInit t te mem = go
  where
    go ty e@(Expr _ node) absBit bytes = case (ty, node) of
      (TInt k, _)
        | absBit `mod` 8 == 0 -> do
            v <- evalScalarInit t te mem e
            Right (foldl (\m (i, b) -> Map.insert (absBit `div` 8 + i) b m) bytes (encodeInt t k v))
      (TBitField (TInt k) w, _)
        | w > 0 -> do
            v <- evalScalarInit t te mem e
            let valBits = convertTo t k v `mod` (2 ^ w)
                upd m p =
                  let bi = p `div` 8
                      bb = p `mod` 8
                      cur = Map.findWithDefault 0 bi m
                      bit = (valBits `div` (2 ^ (p - absBit))) `mod` 2
                      nb = if bit == 1 then cur + 2 ^ bb - ((cur `div` (2 ^ bb)) `mod` 2) * (2 ^ bb) else cur - ((cur `div` (2 ^ bb)) `mod` 2) * (2 ^ bb)
                   in Map.insert bi nb m
            Right (foldl upd bytes [absBit .. absBit + w - 1])
      (TArray el n, InitList elems)
        | toInteger (length elems) <= n ->
            foldM (\b (i, elE) -> go el elE (absBit + i * sizeOf t el * 8) b) bytes (zip [0 ..] elems)
      (TStruct fs, InitList elems)
        | toInteger (length elems) <= toInteger (length fs) ->
            foldM
              ( \b ((nm, fty), elE) -> case fieldLayoutOf t ty nm of
                  Just (bo, bio, _, _) -> go fty elE (absBit + bo * 8 + bio) b
                  Nothing -> Left ("no such field " ++ nm)
              )
              bytes
              (zip fs elems)
      (TUnion fs, InitList elems) -> case (fs, elems) of
        ([], []) -> Right bytes
        ((_, fty) : _, [elE]) -> go fty elE absBit bytes
        _ -> Left "union initializer must have exactly one element"
      _ -> Left "mismatched static initializer"

valueEnvOf :: Target -> [VarDecl] -> Either String ValueEnv
valueEnvOf t vs = do
  mem <- memEnvOf t vs
  Right (Map.fromList [(k, v) | (k, MVInt v) <- Map.toList mem])

-- | The value of an integer expression, in range of its type.
eval :: Target -> TypeEnv -> ValueEnv -> Expr -> Either Fault Integer
eval t tenv venv = evalWith t Map.empty tenv (Map.map MVInt venv)

evalWith :: Target -> FuncMap -> TypeEnv -> MemEnv -> Expr -> Either Fault Integer
evalWith t fenv tenv mem e = (\(v, _, _) -> v) <$> evalStateWith t fenv tenv mem e

-- | The value and its integer kind.
evalTyped :: Target -> TypeEnv -> ValueEnv -> Expr -> Either Fault (Integer, IntKind)
evalTyped t tenv venv = evalTypedWith t Map.empty tenv (Map.map MVInt venv)

evalTypedWith :: Target -> FuncMap -> TypeEnv -> MemEnv -> Expr -> Either Fault (Integer, IntKind)
evalTypedWith t fenv tenv mem e = (\(v, k, _) -> (v, k)) <$> evalStateWith t fenv tenv mem e

evalStateWith :: Target -> FuncMap -> TypeEnv -> MemEnv -> Expr -> Either Fault (Integer, IntKind, MemEnv)
evalStateWith t fenv tenv mem e = do
  (ev, mem') <- evalValStateWith t fenv tenv mem e
  case ev of
    EVInt v k -> Right (v, k, mem')
    EVPtr {} -> Left (Unsupported [] "expected integer value, got pointer")
    EVBytes {} -> Left (Unsupported [] "expected integer value, got struct value")

evalValStateWith :: Target -> FuncMap -> TypeEnv -> MemEnv -> Expr -> Either Fault (EvalVal, MemEnv)
evalValStateWith t = evalValFuel t 64

-- | Total size in bytes of an object (for pointer-arithmetic bounds).
objByteSize :: Target -> TypeEnv -> MemEnv -> String -> Integer
objByteSize t tenv mem obj = case Map.lookup obj tenv of
  Just ty -> sizeOf t ty
  Nothing -> case Map.lookup obj mem of
    Just (MVBytes _ n) -> n
    _ -> 0

-- | Little-endian encoding of a converted integer value.
encodeInt :: Target -> IntKind -> Integer -> [(Integer, Integer)]
encodeInt t k v =
  let sz = sizeOf t (TInt k)
      u = convertTo t k v `mod` (256 ^ sz)
   in [(i, (u `div` (256 ^ i)) `mod` 256) | i <- [0 .. sz - 1]]

decodeInt :: Target -> Path -> String -> Integer -> IntKind -> Map Integer Integer -> Either Fault Integer
decodeInt t path obj off k bytes =
  let sz = sizeOf t (TInt k)
      bs = traverse (\i -> Map.lookup (off + i) bytes) [0 .. sz - 1]
   in case bs of
        Nothing -> Left (Unsupported path ("uninitialized byte of " ++ obj ++ " at offset " ++ show off))
        Just bs' ->
          let mag = sum [b * 256 ^ i | (i, b) <- zip [0 ..] bs']
              bits = toInteger (intBits t k)
              signedVal = if isSigned t k && mag >= 2 ^ (bits - 1) then mag - 2 ^ bits else mag
           in Right (convertTo t k signedVal)

readMem :: Target -> Path -> MemEnv -> String -> Integer -> IntKind -> Either Fault Integer
readMem t path mem obj off ek = case Map.lookup obj mem of
  Just (MVInt v)
    | off == 0 -> Right v
    | otherwise -> Left (UB path PtrOutOfBounds)
  Just (MVArr elems n) ->
    let sz = sizeOf t (TInt ek)
     in if off < 0 || off >= n * sz
          then Left (UB path PtrOutOfBounds)
          else
            if off `mod` sz /= 0
              then Left (Unsupported path ("misaligned dereference of " ++ obj))
              else case Map.lookup (off `div` sz) elems of
                Just v -> Right v
                Nothing -> Left (Unsupported path ("uninitialized element " ++ obj ++ " at byte " ++ show off))
  Just (MVBytes bytes _) -> decodeInt t path obj off ek bytes
  _ -> Left (Unsupported path ("invalid dereference target " ++ obj))

-- | Store through a pointer: the conversion kind is the pointer's pointee
-- kind (the object may belong to a caller scope whose type environment is
-- not in scope here).
writeMem :: Path -> Target -> IntKind -> MemEnv -> String -> Integer -> Integer -> Either Fault MemEnv
writeMem path t k mem obj off val = case Map.lookup obj mem of
  Just (MVInt _)
    | off == 0 -> Right (Map.insert obj (MVInt (convertTo t k val)) mem)
    | otherwise -> Left (UB path PtrOutOfBounds)
  Just (MVArr elems n) ->
    let sz = sizeOf t (TInt k)
     in if off < 0 || off >= n * sz || off `mod` sz /= 0
          then Left (UB path PtrOutOfBounds)
          else Right (Map.insert obj (MVArr (Map.insert (off `div` sz) (convertTo t k val) elems) n) mem)
  Just (MVBytes bytes total) ->
    let sz = sizeOf t (TInt k)
     in if off < 0 || off + sz > total
          then Left (UB path PtrOutOfBounds)
          else Right (Map.insert obj (MVBytes (foldl (\m (i, b) -> Map.insert (off + i) b m) bytes (encodeInt t k val)) total) mem)
  _ -> Left (Unsupported path ("invalid write target " ++ obj))

-- | Read @w@ bits at absolute bit position @absBit@ from a byte map,
-- sign-extending for signed declared kinds.
decodeBits :: Target -> Path -> String -> Integer -> Integer -> IntKind -> Map Integer Integer -> Either Fault Integer
decodeBits t path obj absBit w k bytes =
  let bits = [(p, Map.lookup (p `div` 8) bytes) | p <- [absBit .. absBit + w - 1]]
   in if w == 0
        then Right 0
        else case traverse (\(p, mb) -> case mb of Just b -> Just ((p - absBit, (b `div` (2 ^ (p `mod` 8))) `mod` 2)); Nothing -> Nothing) bits of
          Nothing -> Left (Unsupported path ("uninitialized bit-field byte of " ++ obj))
          Just bs ->
            let mag = sum [bit * 2 ^ i | (i, bit) <- bs]
             in Right (if isSigned t k && mag >= 2 ^ (w - 1) then mag - 2 ^ w else mag)

-- | Write @val@ (converted to the declared kind, truncated to @w@ bits) at
-- absolute bit position @absBit@ in a byte object.
writeBitsMem :: Target -> Path -> MemEnv -> String -> Integer -> Integer -> IntKind -> Integer -> Either Fault MemEnv
writeBitsMem t path mem obj absBit w k val = case Map.lookup obj mem of
  Just (MVBytes bytes total)
    | absBit < 0 || absBit + w > total * 8 -> Left (UB path PtrOutOfBounds)
    | otherwise ->
        let valBits = convertTo t k val `mod` (2 ^ w)
            upd m p =
              let bi = p `div` 8
                  bb = p `mod` 8
                  cur = Map.findWithDefault 0 bi m
                  bit = (valBits `div` (2 ^ (p - absBit))) `mod` 2
                  nb = if bit == 1 then cur + 2 ^ bb - ((cur `div` (2 ^ bb)) `mod` 2) * (2 ^ bb) else cur - ((cur `div` (2 ^ bb)) `mod` 2) * (2 ^ bb)
               in Map.insert bi nb m
         in Right (Map.insert obj (MVBytes (foldl upd bytes [absBit .. absBit + w - 1]) total) mem)
  _ -> Left (Unsupported path ("bit-field write to non-byte object " ++ obj))

-- | Write a bit-field member through its lvalue expression.
writeBitfield :: Target -> FuncMap -> TypeEnv -> Path -> MemEnv -> String -> Integer -> Expr -> IntKind -> Integer -> Integer -> Either Fault MemEnv
writeBitfield t fenv tenv path mem obj off lhs k w v = case exprNode lhs of
  Member base field -> case inferTypeWith t (Map.map funcSig fenv) tenv base of
    Right tb -> case fieldLayoutOf t (case decay tb of TPtr st -> st; st -> st) field of
      Just (_, bitOff, _, _) -> writeBitsMem t path mem obj (off * 8 + bitOff) w k v
      Nothing -> Left (Unsupported path "no such bit-field")
    Left err -> Left (Unsupported path (teMessage err))
  _ -> Left (Unsupported path "bit-field write lhs is not a member")

-- | Function pointers stored inside byte objects are encoded as a
-- 1-based index into the sorted function-name registry (0 = none), so
-- struct/array copies preserve them; decoding uses the same registry.
funPtrIndex :: FuncMap -> String -> Integer
funPtrIndex fenv fname = 1 + toInteger (maybe 0 id (findIndex (== fname) (sort (Map.keys fenv))))

funNameAt :: FuncMap -> Integer -> String
funNameAt fenv iv = case drop (fromIntegral (iv - 1)) (sort (Map.keys fenv)) of
  (n : _) -> n
  [] -> ""

-- | Copy @sz@ bytes (0-based source map) into a byte object at @off@,
-- preserving sparseness (unwritten source bytes clear the target).
copyBytes :: MemEnv -> String -> Integer -> Map Integer Integer -> Integer -> MemEnv
copyBytes mem obj off src sz = case Map.lookup obj mem of
  Just (MVBytes bytes total) ->
    let cleared = foldl (\m i -> Map.delete i m) bytes [off .. off + sz - 1]
        inserted = foldl (\m (i, b) -> Map.insert (off + i) b m) cleared (Map.toList src)
     in Map.insert obj (MVBytes inserted total) mem
  _ -> mem

evalValFuel ::
  Target ->
  Int ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  Expr ->
  Either Fault (EvalVal, MemEnv)
evalValFuel t fuel fenv tenv = ev []
  where
    fsigs = Map.map funcSig fenv
    evInt path mem e = do
      (v, mem1) <- ev path mem e
      case v of
        EVInt n k -> Right (n, k, mem1)
        EVPtr {} -> Left (Unsupported path "expected integer operand")
        EVBytes {} -> Left (Unsupported path "expected integer operand")
    ev :: Path -> MemEnv -> Expr -> Either Fault (EvalVal, MemEnv)
    ev path mem (Expr _ node) = case node of
      Var x -> case (Map.lookup x tenv, Map.lookup x mem) of
        (Just (TInt k), Just (MVInt v)) -> Right (EVInt v k, mem)
        (Just (TPtr pty), Just (MVPtr obj off)) -> Right (EVPtr obj off pty, mem)
        (Just ty@(TFunPtr _ _), Just (MVPtr obj off)) -> Right (EVPtr obj off ty, mem)
        (Just (TArray ety _), Just (MVArr _ _)) -> Right (EVPtr x 0 ety, mem)
        (Just (TArray ety _), Just (MVBytes _ _)) -> Right (EVPtr x 0 ety, mem)
        (Just ty@(TStruct _), Just (MVBytes bytes _)) -> Right (EVBytes bytes ty, mem)
        (Just ty@(TUnion _), Just (MVBytes bytes _)) -> Right (EVBytes bytes ty, mem)
        (Nothing, _) -> case Map.lookup x fsigs of
          Just (FuncSig ret ps _) -> Right (EVPtr x 0 (TFunPtr ret ps), mem)
          Nothing -> unsupported ("no value for " ++ x)
        _ -> unsupported ("no value for " ++ x)
      Lit s -> case literalTypeOf t s of
        Just (v, k) -> Right (EVInt v k, mem)
        Nothing -> unsupported ("bad constant " ++ s)
      Unary op a -> case op of
        LogNot -> do
          (v, mem1) <- ev (path ++ [0]) mem a
          case v of
            EVInt n _ -> Right (EVInt (if n == 0 then 1 else 0) KInt, mem1)
            EVPtr {} -> Right (EVInt 0 KInt, mem1)
        _ -> do
          (v, k, mem1) <- evInt (path ++ [0]) mem a
          let p = promote t k
          (res, rk) <- case op of
            Plus -> Right (v, p)
            Neg -> arith p (negate v)
            BitNot -> Right (if isSigned t p then negate v - 1 else kindMax t p - v, p)
          Right (EVInt res rk, mem1)
      Binary LogAnd a b -> do
        (va, mem1) <- ev (path ++ [0]) mem a
        if isZeroVal va
          then Right (EVInt 0 KInt, mem1)
          else (\(vb, mem2) -> (EVInt (if isZeroVal vb then 0 else 1) KInt, mem2)) <$> ev (path ++ [1]) mem1 b
      Binary LogOr a b -> do
        (va, mem1) <- ev (path ++ [0]) mem a
        if not (isZeroVal va)
          then Right (EVInt 1 KInt, mem1)
          else (\(vb, mem2) -> (EVInt (if isZeroVal vb then 0 else 1) KInt, mem2)) <$> ev (path ++ [1]) mem1 b
      Binary op a b -> do
        (va, mem1) <- ev (path ++ [0]) mem a
        (vb, mem2) <- ev (path ++ [1]) mem1 b
        res <- binaryVal mem2 op va vb
        Right (res, mem2)
      Cond c a b -> do
        (vc, mem1) <- ev (path ++ [0]) mem c
        ta <- staticTy 1 a
        tb <- staticTy 2 b
        case (ta, tb) of
          (TInt ka, TInt kb) -> do
            let k = usualArith t ka kb
            (v, _, mem2) <- if not (isZeroVal vc) then evInt (path ++ [1]) mem1 a else evInt (path ++ [2]) mem1 b
            Right (EVInt (convertTo t k v) k, mem2)
          (TPtr _, TPtr _)
            | ta == tb ->
                if not (isZeroVal vc) then ev (path ++ [1]) mem1 a else ev (path ++ [2]) mem1 b
          _ -> unsupported "incompatible ?: arms"
      Cast tn a -> do
        (v, _, mem1) <- evInt (path ++ [0]) mem a
        case tnType tn of
          TInt k -> Right (EVInt (convertTo t k v) k, mem1)
          ty -> unsupported ("cast to " ++ show ty)
      Comma a b -> do
        (_, mem1) <- ev (path ++ [0]) mem a
        ev (path ++ [1]) mem1 b
      InitList _ -> unsupported "initializer list evaluated as an expression"
      SizeofType tn -> Right (EVInt (sizeOf t (tnType tn)) KULong, mem)
      SizeofExpr a -> case inferTypeWith t fsigs tenv a of
        Right ty -> Right (EVInt (sizeOf t ty) KULong, mem)
        Left err -> unsupported (teMessage err)
      Call fname args -> do
        when (fuel <= 0) (unsupported ("call depth limit exceeded at " ++ fname))
        fn <- maybe (unsupported ("unbound function " ++ fname)) Right (Map.lookup fname fenv)
        when (length args /= length (fnParams fn)) (unsupported ("arity mismatch in call to " ++ fname))
        (mem1, revVals) <-
          foldM
            ( \(m, vs) (i, a) -> do
                (v, m') <- ev (path ++ [i]) m a
                Right (m', v : vs)
            )
            (mem, [])
            (zip [0 ..] args)
        (rv, mem2) <- evalFunc t (fuel - 1) fenv tenv mem1 fn (reverse revVals)
        Right (rv, mem2)
      IndirectCall f args -> do
        when (fuel <= 0) (unsupported "call depth limit exceeded at indirect call")
        (fv, mem1) <- ev (path ++ [0]) mem f
        case fv of
          EVPtr fname 0 (TFunPtr _ _) -> do
            fn <- maybe (unsupported ("unbound function " ++ fname)) Right (Map.lookup fname fenv)
            when (length args /= length (fnParams fn)) (unsupported ("arity mismatch in indirect call to " ++ fname))
            (mem2, revVals) <-
              foldM
                ( \(m, vs) (i, a) -> do
                    (v, m') <- ev (path ++ [i + 1]) m a
                    Right (m', v : vs)
                )
                (mem1, [])
                (zip [0 ..] args)
            (rv, mem3) <- evalFunc t (fuel - 1) fenv tenv mem2 fn (reverse revVals)
            Right (rv, mem3)
          _ -> unsupported "indirect call of a non-function-pointer value"
      IncDec fix op x -> case (Map.lookup x tenv, Map.lookup x mem) of
        (Just (TInt kx), Just (MVInt vx)) -> do
          let bop = if op == Inc then Add else Sub
          (res, _) <- binaryInt bop vx kx 1 KInt
          let newV = convertTo t kx res
              mem1 = Map.insert x (MVInt newV) mem
              outV = if fix == Pre then newV else vx
          Right (EVInt outV kx, mem1)
        _ -> unsupported ("++/-- on non-integer " ++ x)
      Assign x a -> case Map.lookup x tenv of
        Just (TInt kx) -> do
          (va, _, mem1) <- evInt (path ++ [0]) mem a
          let newV = convertTo t kx va
          Right (EVInt newV kx, Map.insert x (MVInt newV) mem1)
        _ -> unsupported ("assignment to non-integer " ++ x)
      CompoundAssign x op a -> do
        unless (isCompoundOp op) (unsupported ("bad compound op " ++ binOpSymbol op))
        case (Map.lookup x tenv, Map.lookup x mem) of
          (Just (TInt kx), Just (MVInt vx)) -> do
            (va, ka, mem1) <- evInt (path ++ [0]) mem a
            (res, _) <- binaryInt op vx kx va ka
            let newV = convertTo t kx res
            Right (EVInt newV kx, Map.insert x (MVInt newV) mem1)
          _ -> unsupported ("compound assignment to non-integer " ++ x)
      AddrOf a -> case exprNode a of
        Var f
          | Just sig <- Map.lookup f fsigs, not (Map.member f tenv) -> Right (EVPtr f 0 (TFunPtr (fsRet sig) (fsParams sig)), mem)
        _ -> do
          ((obj, off), ty, mem1) <- evalAddrTop t fuel fenv tenv (path ++ [0]) mem a
          Right (EVPtr obj off ty, mem1)
      Deref a -> do
        (vp, mem1) <- ev (path ++ [0]) mem a
        case vp of
          EVPtr obj off pty -> do
            v <- decodeAddrValue path mem1 obj off pty
            Right (v, mem1)
          _ -> unsupported "dereference of a non-pointer"
      Member base field -> do
        tb <- staticTy 0 base
        case tb of
          TPtr sty -> do
            ((obj, off), fty, mem1) <- evalAddrTop t fuel fenv tenv path mem (Expr (TInt KInt) (Member base field))
            case fty of
              TBitField (TInt k) w -> do
                let (_, bitOff, _, _) = case fieldLayoutOf t sty field of Just x -> x; Nothing -> (0, 0, Nothing, fty)
                iv <- decodeBitsFromObject path mem1 obj (off * 8 + bitOff) w k
                Right (EVInt iv (bfPromotedKind t k w), mem1)
              _ -> do
                v <- decodeAddrValue path mem1 obj off fty
                Right (v, mem1)
          _ -> do
            (v, mem1) <- ev (path ++ [0]) mem base
            case v of
              EVBytes bytes sty -> do
                case (fieldTypeOf sty field, fieldLayoutOf t sty field) of
                  (Just (TInt ek), Just (foff, _, _, _)) -> do
                    iv <- decodeInt t path "temporary" foff ek bytes
                    Right (EVInt iv ek, mem1)
                  (Just (TBitField (TInt k) w), Just (foff, bitOff, _, _)) -> do
                    iv <- decodeBits t path "temporary" (foff * 8 + bitOff) w k bytes
                    Right (EVInt iv (bfPromotedKind t k w), mem1)
                  (Just fty@(TStruct _), Just (foff, _, _, _)) -> Right (EVBytes (subBytes bytes foff (sizeOf t fty)) fty, mem1)
                  (Just fty@(TUnion _), Just (foff, _, _, _)) -> Right (EVBytes (subBytes bytes foff (sizeOf t fty)) fty, mem1)
                  (Just (TFunPtr ret ps), Just (foff, _, _, _)) -> do
                    iv <- decodeInt t path "temporary" foff KULLong bytes
                    Right (EVPtr (funNameAt fenv iv) 0 (TFunPtr ret ps), mem1)
                  _ -> unsupported "member of a struct temporary"
              _ -> unsupported "member of a non-struct value"
      Index base dims idxs -> do
        ((obj, off), ety, mem1) <- evalAddrTop t fuel fenv tenv path mem (Expr (TInt KInt) (Index base dims idxs))
        v <- decodeAddrValue path mem1 obj off ety
        Right (v, mem1)
      where
        unsupported msg = Left (Unsupported path msg)
        ub kind = Left (UB path kind)
        truth b = (if b then 1 else 0, KInt)
        isZeroVal = \case
          EVInt n _ -> n == 0
          EVPtr {} -> False
          EVBytes {} -> False
        staticTy i x = case decay <$> inferTypeWith t fsigs tenv x of
          Right ty -> Right ty
          Left err -> Left (Unsupported (path ++ [i]) (teMessage err))
        decodeBitsFromObject :: Path -> MemEnv -> String -> Integer -> Integer -> IntKind -> Either Fault Integer
        decodeBitsFromObject dpath mem obj absBit w k = case Map.lookup obj mem of
          Just (MVBytes bytes _) -> decodeBits t dpath obj absBit w k bytes
          _ -> Left (Unsupported dpath "bit-field read from a non-byte object")
        decodeAddrValue :: Path -> MemEnv -> String -> Integer -> CType -> Either Fault EvalVal
        decodeAddrValue dpath mem obj off = \case
          TInt ek -> (\v -> EVInt v ek) <$> readMem t dpath mem obj off ek
          TArray e _ -> Right (EVPtr obj off e)
          sty@(TStruct _) -> (\b -> EVBytes b sty) <$> sliceBytes dpath mem obj off (sizeOf t sty)
          sty@(TUnion _) -> (\b -> EVBytes b sty) <$> sliceBytes dpath mem obj off (sizeOf t sty)
          TFunPtr ret ps -> do
            bs <- sliceBytes dpath mem obj off (sizeOf t (TFunPtr ret ps))
            let iv = sum [(b * 256 ^ i) | (i, b) <- zip [0 ..] (map snd (Map.toList bs))]
            Right (EVPtr (funNameAt fenv iv) 0 (TFunPtr ret ps))
          TPtr _ -> Left (Unsupported dpath "pointer stored inside an object is not modeled")
          TBitField _ _ -> Left (Unsupported dpath "bit-field read needs field layout (handled by Member)")
        subBytes bytes off sz = Map.fromList [(i - off, b) | (i, b) <- Map.toList bytes, i >= off, i < off + sz]
        sliceBytes :: Path -> MemEnv -> String -> Integer -> Integer -> Either Fault (Map Integer Integer)
        sliceBytes dpath mem obj off sz = case Map.lookup obj mem of
          Just (MVBytes bytes _) -> Right (Map.fromList [(i, b) | i <- [0 .. sz - 1], Just b <- [Map.lookup (off + i) bytes]])
          _ -> Left (Unsupported dpath "struct value from a non-byte object")
        arith k v
          | isSigned t k = if inRange t k v then Right (v, k) else ub SignedOverflow
          | otherwise = Right (convertTo t k v, k)
        binaryVal memCur op va vb = case (va, vb) of
          (EVInt a ka, EVInt b kb) -> uncurry EVInt <$> binaryInt op a ka b kb
          (EVPtr obj off pty, EVInt d _)
            | op `elem` [Add, Sub] ->
                ptrShift memCur obj off pty (if op == Add then d else negate d)
          (EVInt d _, EVPtr obj off pty)
            | op == Add ->
                ptrShift memCur obj off pty d
          (EVPtr o1 off1 pty1, EVPtr o2 off2 _)
            | op == Sub ->
                if o1 == o2 then Right (EVInt ((off1 - off2) `div` sizeOf t pty1) KLong) else ub PtrOutOfBounds
            | isComparisonOp op ->
                if o1 == o2
                  then Right (EVInt (if compareOp op off1 off2 then 1 else 0) KInt)
                  else case op of
                    -- Equality of pointers to different objects is defined
                    -- (neither is null here, so unequal); relational
                    -- comparison and subtraction are not.
                    Eq -> Right (EVInt 0 KInt)
                    Ne -> Right (EVInt 1 KInt)
                    _ -> ub PtrOutOfBounds
          _ -> unsupported ("binary " ++ binOpSymbol op ++ " on incompatible values")
        ptrShift memCur obj off pty delta =
          let off' = off + delta * sizeOf t pty
              total = objByteSize t tenv memCur obj
           in if off' >= 0 && off' <= total
                then Right (EVPtr obj off' pty)
                else ub PtrOutOfBounds
        binaryInt op va ka vb kb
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
            divide f
              | y == 0 = ub DivByZero
              | isSigned t c && not (inRange t c (x `quot` y)) = ub DivOverflow
              | otherwise = Right (f x y, c)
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

prefixFault :: Path -> Fault -> Fault
prefixFault pre = \case
  UB p k -> UB (pre ++ p) k
  Unsupported p m -> Unsupported (pre ++ p) m
  err -> err

-- | The address (object, byte offset) and type of an lvalue expression.
evalAddrTop :: Target -> Int -> FuncMap -> TypeEnv -> Path -> MemEnv -> Expr -> Either Fault ((String, Integer), CType, MemEnv)
evalAddrTop t fuel fenv tenv apath mem (Expr _ node) = case node of
  Var x -> case Map.lookup x tenv of
    Just ty -> Right ((x, 0), ty, mem)
    Nothing -> Left (Unsupported apath ("address of unbound variable " ++ x))
  Deref p -> do
    (v, mem1) <- first (prefixFault (apath ++ [0])) (evalValFuel t fuel fenv tenv mem p)
    case v of
      EVPtr obj off pty -> Right ((obj, off), pty, mem1)
      _ -> Left (Unsupported apath "dereference of a non-pointer")
  Index base dims idxs -> do
    ((obj, off), aty, mem1) <- evalAddrTop t fuel fenv tenv (apath ++ [0]) mem base
    (ivs, mem2) <-
      foldM
        ( \(acc, m) (i, idx) -> do
            (v, m') <- first (prefixFault (apath ++ [i + 1])) (evalValFuel t fuel fenv tenv m idx)
            case v of
              EVInt n _ -> Right (n : acc, m')
              _ -> Left (Unsupported (apath ++ [i + 1]) "expected integer index")
        )
        ([], mem1)
        (zip [0 ..] idxs)
    let ivs' = reverse ivs
    if arrayDims aty /= dims || null dims || length idxs > length dims
      then Left (Unsupported apath "subscript of non-array or wrong dimensions")
      else
        if any (\(iv, d) -> iv < 0 || iv >= d) (zip ivs' dims)
          then Left (UB apath IndexOutOfBounds)
          else
            let flat = sum [iv * product (drop (i + 1) dims) | (i, iv) <- zip [0 ..] ivs']
             in Right ((obj, off + flat * sizeOf t (peelAll aty)), peelDimsN aty (length idxs), mem2)
  Member base field -> do
    tb <- case inferTypeWith t (Map.map funcSig fenv) tenv base of
      Right ty -> Right ty
      Left err -> Left (Unsupported (apath ++ [0]) (teMessage err))
    ((obj, off), sty, mem1) <- case decay tb of
      TPtr st -> do
        (v, mem1) <- first (prefixFault (apath ++ [0])) (evalValFuel t fuel fenv tenv mem base)
        case v of
          EVPtr o o2 _ -> Right ((o, o2), st, mem1)
          _ -> Left (Unsupported apath "member of a non-pointer")
      _ -> evalAddrTop t fuel fenv tenv (apath ++ [0]) mem base
    case (fieldTypeOf sty field, fieldOffsetOf t sty field) of
      (Just fty, Just foff) -> Right ((obj, off + foff), fty, mem1)
      _ -> Left (Unsupported apath ("no member " ++ field))
  _ -> Left (Unsupported apath "not an lvalue")
  where
    peelAll = \case
      TArray e _ -> peelAll e
      ty -> ty
    peelDimsN ty 0 = ty
    peelDimsN (TArray e _) n = peelDimsN e (n - 1)
    peelDimsN ty _ = ty

-- | Call a helper: its parameters (integers by value, pointers referring
-- to caller objects) and locals live in the caller's object store, whose
-- keys are object names. Generator names are unique per function, so the
-- callee's own bindings never shadow a caller object; on return, only
-- caller objects are kept (writes through pointer parameters included),
-- with any caller binding the callee deleted restored.
evalFunc :: Target -> Int -> FuncMap -> TypeEnv -> MemEnv -> FuncDef -> [EvalVal] -> Either Fault (EvalVal, MemEnv)
evalFunc t fuel fenv callerTenv callerMem fn argVals = do
  paramList <- mapM convertParam (zip (fnParams fn) argVals)
  let paramEnv = [(p, tnType tn) | (p, tn) <- fnParams fn]
      varEnv = [(vdName v, tnType (vdTypeName v)) | v <- fnVars fn]
      -- The callee also sees the caller's types (globals), shadowed by its
      -- own parameters and locals (generator names are unique, so this is
      -- only a formality).
      tenv' = Map.union (Map.fromList (paramEnv ++ varEnv)) callerTenv
  (_, localMem) <-
    either (Left . Unsupported []) Right $
      memEnvOfWith t (Map.fromList paramEnv) (Map.fromList paramList) (fnVars fn)
  let mem0 = Map.union localMem callerMem
      back mem1 = Map.union (Map.filterWithKey (\k _ -> Map.member k callerMem) mem1) callerMem
  (mem1, _, ctrl0) <- evalStmtsFuel t fuel fenv tenv' mem0 (Just (fnName fn)) (fnBody fn)
  when (ctrl0 /= CNormal) (Left (Unsupported [] ("unresolved control transfer in " ++ fnName fn)))
  (rv, mem2) <-
    first (wrapRet (fnName fn)) $
      evalValFuel t fuel fenv tenv' mem1 (fnReturn fn)
  case (tnType (fnRet fn), rv) of
    (TInt rk, EVInt v _) -> Right (EVInt (convertTo t rk v) rk, back mem2)
    (sty@(TStruct _), EVBytes _ sty2) | sty == sty2 -> Right (rv, back mem2)
    (sty@(TUnion _), EVBytes _ sty2) | sty == sty2 -> Right (rv, back mem2)
    (ty, _) -> Left (Unsupported [] ("unsupported return type " ++ show ty))
  where
    wrapRet name = \case
      UB p k -> UBInFunc name LocReturn p k
      err -> err
    convertParam ((p, TypeName _ pty), av) = case (pty, av) of
      (TInt k, EVInt v _) -> Right (p, MVInt (convertTo t k v))
      (TPtr pk, EVPtr obj off ek) | pk == ek -> Right (p, MVPtr obj off)
      (sty@(TStruct _), EVBytes bytes sty2) | sty == sty2 -> Right (p, MVBytes bytes (sizeOf t sty))
      (sty@(TUnion _), EVBytes bytes sty2) | sty == sty2 -> Right (p, MVBytes bytes (sizeOf t sty))
      _ -> Left (Unsupported [] ("argument type mismatch for parameter " ++ p))

evalStmtsWith ::
  Target ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  [Stmt] ->
  Either String (MemEnv, [Integer])
evalStmtsWith t fenv tenv mem ss = case evalStmtsFuel t 64 fenv tenv mem Nothing ss of
  Right (mem', outs, CNormal) -> Right (mem', outs)
  Right (_, _, ctrl) -> Left ("unresolved control transfer: " ++ show ctrl)
  Left f -> Left (show f)

-- | How a statement list finished: normally, or via break/continue/goto
-- propagating to the enclosing loop, switch or labelled list.
data Control = CNormal | CBreak | CContinue | CGoto String
  deriving (Eq, Show)

evalStmtsFuel ::
  Target ->
  Int ->
  FuncMap ->
  TypeEnv ->
  MemEnv ->
  Maybe String ->
  [Stmt] ->
  Either Fault (MemEnv, [Integer], Control)
evalStmtsFuel t fuel fenv tenv mem0 mfn ss0 = runList tenv mem0 ss0
  where
    wrapS f = \case
      UBInFunc fn (LocBody sp) p k | Just fn == mfn -> UBInFunc fn (LocBody (f sp)) p k
      err -> err
    wrapE sp = \case
      UB p k -> maybe (UB p k) (\fn -> UBInFunc fn (LocBody sp) p k) mfn
      err -> err
    evalE sp te me e = do
      (ev, me1) <- first (wrapE sp) (evalValFuel t fuel fenv te me e)
      case ev of
        EVInt v k -> Right (v, k, me1)
        EVPtr {} -> Left (Unsupported [] "expected integer value in statement")
    runList tenvL mem ss = go [] mem 0 0
      where
        go acc mem pc steps
          | pc >= length ss = Right (mem, reverse acc, CNormal)
          | steps > 100000 = Left (Unsupported [] "statement step limit exceeded")
          | otherwise = do
              (mem1, outs, ctrl) <- evalStmt tenvL pc mem (ss !! pc)
              let acc' = reverse outs ++ acc
              case ctrl of
                CNormal -> go acc' mem1 (pc + 1) (steps + 1)
                CGoto lab -> case findLabel lab ss of
                  Just j -> go acc' mem1 j (steps + 1)
                  Nothing -> Right (mem1, reverse acc', CGoto lab)
                other -> Right (mem1, reverse acc', other)
        findLabel lab ss = goIdx 0
          where
            goIdx j
              | j >= length ss = Nothing
              | labelOf (ss !! j) == Just lab = Just j
              | otherwise = goIdx (j + 1)
            labelOf = \case
              SLabel l _ -> Just l
              _ -> Nothing
    evalStmt tenvL i mem = \case
      SPrint e -> do
        (v, _, mem1) <- evalE (AtStmt i SubExpr) tenvL mem e
        Right (mem1, [convertTo t KULLong v], CNormal)
      SAssign x e -> case Map.lookup x tenvL of
        Just (TInt k) -> do
          (v, _, mem1) <- evalE (AtStmt i SubExpr) tenvL mem e
          Right (Map.insert x (MVInt (convertTo t k v)) mem1, [], CNormal)
        _ -> Left (Unsupported [] ("assignment to non-integer " ++ x))
      SIndexAssign a dims idxs e -> case (Map.lookup a tenvL, Map.lookup a mem) of
        (Just ty, Just (MVArr elems total))
          | arrayDims ty == dims && length idxs == length dims && total == arrayTotal ty && not (null dims)
          , Just k <- baseKindOfC ty -> do
              (ivs, mem1) <-
                foldM
                  ( \(acc, m) (j, idx) -> do
                      (iv, _, m') <- evalE (AtStmt i (SubIndexAt j)) tenvL m idx
                      Right (iv : acc, m')
                  )
                  ([], mem)
                  (zip [0 ..] idxs)
              let ivs' = reverse ivs
              case [(j, iv) | (j, (iv, d)) <- zip [0 ..] (zip ivs' dims), iv < 0 || iv >= d] of
                (j, _) : _ -> Left (wrapE (AtStmt i (SubIndexAt j)) (UB [] IndexOutOfBounds))
                [] -> do
                  (v, _, mem2) <- evalE (AtStmt i SubExpr) tenvL mem1 e
                  let flat = sum [iv * product (drop (j + 1) dims) | (j, iv) <- zip [0 ..] ivs']
                      elems' = case Map.lookup a mem2 of
                        Just (MVArr es _) -> es
                        _ -> elems
                  Right (Map.insert a (MVArr (Map.insert flat (convertTo t k v) elems') total) mem2, [], CNormal)
        _ -> Left (Unsupported [] ("indexed assignment to non-array " ++ a))
      SDerefAssign p e -> case (Map.lookup p tenvL, Map.lookup p mem) of
        (Just (TPtr (TInt ek)), Just (MVPtr obj off)) -> do
          (v, _, mem1) <- evalE (AtStmt i SubExpr) tenvL mem e
          mem2 <- first (wrapE (AtStmt i SubExpr)) (writeMem [] t ek mem1 obj off v)
          Right (mem2, [], CNormal)
        _ -> Left (Unsupported [] ("dereference assignment through non-pointer " ++ p))
      SPtrAssign p pe -> case Map.lookup p tenvL of
        Just (TPtr pty) -> do
          (ev, mem1) <- first (wrapE (AtStmt i SubExpr)) (evalValFuel t fuel fenv tenvL mem pe)
          case ev of
            EVPtr obj off ty | ty == pty -> Right (Map.insert p (MVPtr obj off) mem1, [], CNormal)
            _ -> Left (Unsupported [] ("pointer assignment type mismatch for " ++ p))
        _ -> Left (Unsupported [] ("pointer assignment to non-pointer " ++ p))
      SLvalueAssign lhs rhs -> do
        ((obj, off), lty, mem1) <- first wrapLhs (evalAddrTop t fuel fenv tenvL [] mem lhs)
        case lty of
          TInt ek -> do
            (v, _, mem2) <- evalE (AtStmt i SubExpr) tenvL mem1 rhs
            mem3 <- first (wrapE (AtStmt i SubExpr)) (writeMem [] t ek mem2 obj off v)
            Right (mem3, [], CNormal)
          TBitField (TInt k) w -> do
            (v, _, mem2) <- evalE (AtStmt i SubExpr) tenvL mem1 rhs
            mem3 <- first (wrapE (AtStmt i SubExpr)) (writeBitfield t fenv tenvL [] mem2 obj off lhs k w v)
            Right (mem3, [], CNormal)
          TFunPtr _ _ -> do
            (rv, mem2) <- first (wrapE (AtStmt i SubExpr)) (evalValFuel t fuel fenv tenvL mem1 rhs)
            case rv of
              EVPtr fname 0 _ -> do
                mem3 <- first (wrapE (AtStmt i SubExpr)) (writeMem [] t KULLong mem2 obj off (funPtrIndex fenv fname))
                Right (mem3, [], CNormal)
              _ -> Left (Unsupported [] "function-pointer assignment from a non-function value")
          _ -> do
            (rv, mem2) <- first (wrapE (AtStmt i SubExpr)) (evalValFuel t fuel fenv tenvL mem1 rhs)
            case rv of
              EVBytes bytes _ -> Right (copyBytes mem2 obj off bytes (sizeOf t lty), [], CNormal)
              _ -> Left (Unsupported [] "struct assignment from a non-struct value")
        where
          wrapLhs = \case
            UB p k -> case (exprNode lhs, mfn, p) of
              (Index _ _ _, Just fn, (j : rest)) | j >= 1 -> UBInFunc fn (LocBody (AtStmt i (SubIndexAt (j - 1)))) rest k
              _ -> UB p k
            err -> err
      SIf c ts es -> do
        (vc, _, mem1) <- evalE (AtStmt i SubCond) tenvL mem c
        let (branch, mkSub) = if vc /= 0 then (ts, SubThen) else (es, SubElse)
        first (wrapS (AtStmt i . mkSub)) (runList tenvL mem1 branch)
      SFor iv n body -> do
        let tenv' = Map.insert iv (TInt KInt) tenvL
            loop m0 acc iter
              | iter >= n = Right (m0, reverse acc, CNormal)
              | otherwise = do
                  (m1, o1, ctrl) <-
                    first (wrapS (AtStmt i . SubLoop)) $
                      runList tenv' (Map.insert iv (MVInt (toInteger iter)) m0) body
                  let m2 = Map.delete iv m1
                      acc' = reverse o1 ++ acc
                  case ctrl of
                    CNormal -> loop m2 acc' (iter + 1)
                    CContinue -> loop m2 acc' (iter + 1)
                    CBreak -> Right (m2, reverse acc', CNormal)
                    CGoto lab -> Right (m2, reverse acc', CGoto lab)
        loop mem [] 0
      SWhile c body -> do
        let loop m0 acc steps
              | steps > 100000 = Left (Unsupported [] "loop iteration limit exceeded")
              | otherwise = do
                  (vc, _, m1) <- evalE (AtStmt i SubCond) tenvL m0 c
                  if vc == 0
                    then Right (m1, reverse acc, CNormal)
                    else do
                      (m2, o2, ctrl) <- first (wrapS (AtStmt i . SubLoop)) (runList tenvL m1 body)
                      let acc' = reverse o2 ++ acc
                      case ctrl of
                        CNormal -> loop m2 acc' (steps + 1)
                        CContinue -> loop m2 acc' (steps + 1)
                        CBreak -> Right (m2, reverse acc', CNormal)
                        CGoto lab -> Right (m2, reverse acc', CGoto lab)
        loop mem [] 0
      SDoWhile body c -> do
        let loop m0 acc steps
              | steps > 100000 = Left (Unsupported [] "loop iteration limit exceeded")
              | otherwise = do
                  (m1, o1, ctrl) <- first (wrapS (AtStmt i . SubLoop)) (runList tenvL m0 body)
                  let acc' = reverse o1 ++ acc
                  case ctrl of
                    CBreak -> Right (m1, reverse acc', CNormal)
                    CGoto lab -> Right (m1, reverse acc', CGoto lab)
                    _ -> do
                      (vc, _, m2) <- evalE (AtStmt i SubCond) tenvL m1 c
                      if vc == 0 then Right (m2, reverse acc', CNormal) else loop m2 acc' (steps + 1)
        loop mem [] 0
      SSwitch c cases def -> do
        (vc, kc, mem1) <- evalE (AtStmt i SubCond) tenvL mem c
        let pk = promote t kc
            v = convertTo t pk vc
            matched =
              [ j
              | (j, (lab, _)) <- zip [0 ..] cases
              , Just lv <- [constValueOf t lab]
              , convertTo t pk lv == v
              ]
            execFrom m0 acc j
              | j < length cases = do
                  (m1, o1, ctrl) <- first (wrapS (AtStmt i . SubCase j)) (runList tenvL m0 (snd (cases !! j)))
                  let acc' = reverse o1 ++ acc
                  case ctrl of
                    CNormal -> execFrom m1 acc' (j + 1)
                    CBreak -> Right (m1, reverse acc', CNormal)
                    other -> Right (m1, reverse acc', other)
              | otherwise = do
                  (m1, o1, ctrl) <- first (wrapS (AtStmt i . SubDefault)) (runList tenvL m0 def)
                  case ctrl of
                    CBreak -> Right (m1, reverse acc ++ o1, CNormal)
                    other -> Right (m1, reverse acc ++ o1, other)
        case matched of
          j : _ -> execFrom mem1 [] j
          [] -> execFrom mem1 [] (length cases)
      SBreak -> Right (mem, [], CBreak)
      SContinue -> Right (mem, [], CContinue)
      SGoto lab -> Right (mem, [], CGoto lab)
      SLabel _ s -> first (wrapS (AtStmt i . SubLabel)) (evalStmt tenvL i mem s)
