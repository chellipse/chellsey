-- | The type-directed expression generator: @genExpr env ty@ produces an
-- expression whose value type is @ty@, choosing only among the productions
-- that C's typing rules say yield @ty@. Each node is annotated with the
-- type that was asked for; the type checker later verifies the claim.
module FuzzGen.Gen
  ( GenConfig (..)
  , defaultConfig
  , Env (..)
  , genExpr
  , genKind
  , genValueIn
  , genValue
  , genLiteral
  , genLiteralOfValue
  , genSpelling
  , genObjectType
  , genTypeName
  , pointerTypes
  )
where

import Data.List (nub)
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Literal
import Test.QuickCheck

data GenConfig = GenConfig
  { cfgExprs :: Int
  , cfgMaxDepth :: Int
  , cfgPointers :: Bool
  , cfgDigitSeparators :: Bool
  , cfgBinaryConstants :: Bool
  , cfgSkipToLevel2 :: Double
  }
  deriving (Show)

-- | M0 runs everything in -std=c23, where binary constants and digit
-- separators are standard.
defaultConfig :: GenConfig
defaultConfig =
  GenConfig
    { cfgExprs = 40
    , cfgMaxDepth = 5
    , cfgPointers = False
    , cfgDigitSeparators = True
    , cfgBinaryConstants = True
    , cfgSkipToLevel2 = 0.3
    }

data Env = Env
  { envTarget :: Target
  , envConfig :: GenConfig
  , envVars :: [(String, CType)]
  , envMutable :: [(String, IntKind)]
  , envAllowEffects :: Bool
  , envFuncs :: [(String, FuncSig)]
  , envDepth :: Int
  , envCallBudget :: Int
  }

deeper :: Env -> Env
deeper env = env {envDepth = envDepth env - 1}

noEffects :: Env -> Env
noEffects env = env {envAllowEffects = False}

excludeVars :: [String] -> Env -> Env
excludeVars ws env =
  env
    { envVars = filter ((`notElem` ws) . fst) (envVars env)
    , envMutable = filter ((`notElem` ws) . fst) (envMutable env)
    }

-- | An expression whose value type (after array decay) is the given type.
genExpr :: Env -> CType -> Gen Expr
genExpr env = \case
  TInt k -> genInt env k
  ty@(TPtr _) -> genPtr env ty
  ty -> error ("genExpr: no values of type " ++ show ty)

-- | A random integer kind, weighted towards int (whose expressions reach
-- the comparison and logical operators).
genKind :: Gen IntKind
genKind = frequency ((4, pure KInt) : [(1, pure k) | k <- allKinds, k /= KInt])

genInt :: Env -> IntKind -> Gen Expr
genInt env k
  | envDepth env <= 0 = leafInt env k
  | otherwise = frequency (filter ((> 0) . fst) productions)
  where
    t = envTarget env
    sub = deeper env
    ty = TInt k
    node = Expr ty
    promoted = promote t k == k
    pairs = [(a, b) | a <- allKinds, b <- allKinds, usualArith t a b == k]
    ptrs = if cfgPointers (envConfig env) then pointerTypes env else []
    matchingFuncs = [(f, sig) | (f, sig) <- envFuncs env, fsRet sig == ty]
    canCall = envCallBudget env > 0 && not (null (envFuncs env))
    eff = envAllowEffects env
    mutK = [x | (x, k') <- envMutable env, k' == k]
    productions =
      [ (3, leafInt env k)
      , (2, castFrom sub k)
      , (if eff then 3 else 1, Expr ty <$> (Comma <$> (genKind >>= genInt sub) <*> genInt sub k))
      , (if eff && not (null mutK) then 3 else 0, genIncDec mutK k)
      , (if eff && not (null mutK) then 4 else 0, genCompound sub mutK k)
      , (if canCall && not (null matchingFuncs) then 5 else 0, genCall sub matchingFuncs)
      , (if canCall && null matchingFuncs then 2 else 0, genCastCall sub k (envFuncs env))
      , (if promoted then 2 else 0, genUnary sub k)
      , (if promoted then 2 else 0, genShift sub k)
      , (if null pairs then 0 else 6, genArith sub k pairs)
      , (if null pairs then 0 else if eff then 3 else 2, genCond sub k pairs)
      , (if k == KInt then 3 else 0, genCompare sub)
      , (if k == KInt then if eff then 3 else 1 else 0, genLogical sub)
      , (if k == KInt then 1 else 0, node . Unary LogNot <$> (genKind >>= genInt sub))
      , (if k == KULong then 1 else 0, node . SizeofType <$> genTypeName 2)
      , (if k == KULong then 1 else 0, node . SizeofExpr <$> (genKind >>= genInt (noEffects sub)))
      , (if k == KLong && not (null ptrs) then 2 else 0, genPtrDiff sub ptrs)
      , (if k == KInt && not (null ptrs) then 2 else 0, genPtrTest sub ptrs)
      , (if k == KULong && not (null ptrs) then 1 else 0, genSizeofPtr sub ptrs)
      ]

leafInt :: Env -> IntKind -> Gen Expr
leafInt env k = frequency (filter ((> 0) . fst) choices)
  where
    t = envTarget env
    vars = [Expr ty (Var x) | (x, ty@(TInt k')) <- envVars env, k' == k]
    mutK = [x | (x, k') <- envMutable env, k' == k]
    choices =
      [ (if null vars then 0 else 3, elements vars)
      , (if envAllowEffects env && not (null mutK) then 1 else 0, genIncDec mutK k)
      , (if isLiteralKind k then 2 else 0, genLiteral env k)
      , (if isLiteralKind k then 0 else 1, castLiteral)
      ]
    -- No constant has a type below int: spell one as a cast, sometimes of
    -- a value outside the target's range (an implementation-defined but
    -- well-defined conversion).
    castLiteral = do
      v <- frequency [(4, genValueIn 0 (kindMax t k)), (1, genValueIn 0 (kindMax t KInt))]
      e <- genLiteralOfValue env KInt v
      tn <- genSpelling k
      pure (Expr (TInt k) (Cast (TypeName tn (TInt k)) e))

genIncDec :: [String] -> IntKind -> Gen Expr
genIncDec mutK k =
  Expr (TInt k) <$> (IncDec <$> elements [Pre, Post] <*> elements [Inc, Dec] <*> elements mutK)

genCompound :: Env -> [String] -> IntKind -> Gen Expr
genCompound env mutK k = do
  let t = envTarget env
      pureEnv = noEffects env
      pl = promote t k
  x <- elements mutK
  op <- elements [Add, Sub, Mul, Div, Mod, Shl, Shr, BitAnd, BitXor, BitOr]
  rhs <-
    if isShiftOp op
      then
        frequency
          [ (3, choose (0, toInteger (intBits t pl) - 1) >>= genLiteralOfValue pureEnv KInt)
          , (2, genKind >>= genInt pureEnv)
          ]
      else genKind >>= genInt pureEnv
  pure (Expr (TInt k) (CompoundAssign x op rhs))

-- | Generate two unsequenced operands safely: at most one operand may
-- contain side effects, and the other operand is pure and cannot read any
-- variable written by the side-effecting operand.
genUnseqPair :: Env -> (Env -> Gen Expr) -> (Env -> Gen Expr) -> Gen (Expr, Expr)
genUnseqPair env gA gB
  | not (envAllowEffects env) = (,) <$> gA (noEffects env) <*> gB (noEffects env)
  | otherwise = do
      side <- frequency [(2, pure (0 :: Int)), (1, pure 1), (1, pure 2)]
      case side of
        1 -> do
          a <- gA env
          b <- gB (noEffects (excludeVars (writesOf a) env))
          pure (a, b)
        2 -> do
          b <- gB env
          a <- gA (noEffects (excludeVars (writesOf b) env))
          pure (a, b)
        _ -> (,) <$> gA (noEffects env) <*> gB (noEffects env)

castFrom :: Env -> IntKind -> Gen Expr
castFrom env k = do
  a <- genKind >>= genInt env
  tn <- genSpelling k
  pure (Expr (TInt k) (Cast (TypeName tn (TInt k)) a))

genCall :: Env -> [(String, FuncSig)] -> Gen Expr
genCall env fs = do
  (f, FuncSig ret ps) <- elements fs
  let argDepth = if length ps > 4 then min (envDepth env) 1 else min (envDepth env) 2
      argEnv = env {envDepth = argDepth, envCallBudget = envCallBudget env - 1}
  args <- genArgs argEnv ps
  pure (Expr ret (Call f args))
  where
    genArg aenv (TInt pk) = do
      ak <- frequency [(1, pure pk), (1, genKind)]
      genInt aenv ak
    genArg _ ty = error ("genCall: non-integer param " ++ show ty)
    genArgs _ [] = pure []
    genArgs aenv ps
      | not (envAllowEffects aenv) = mapM (genArg (noEffects aenv)) ps
      | otherwise = do
          effIdx <- frequency [(2, pure (-1)), (1, choose (0, length ps - 1))]
          if effIdx < 0
            then mapM (genArg (noEffects aenv)) ps
            else do
              effArg <- genArg aenv (ps !! effIdx)
              let otherEnv = noEffects (excludeVars (writesOf effArg) aenv)
              mapM
                (\(i, pty) -> if i == effIdx then pure effArg else genArg otherEnv pty)
                (zip [0 ..] ps)

genCastCall :: Env -> IntKind -> [(String, FuncSig)] -> Gen Expr
genCastCall env k fs = do
  c <- genCall env fs
  tn <- genSpelling k
  pure (Expr (TInt k) (Cast (TypeName tn (TInt k)) c))

-- | -, + and ~ yield the promoted operand type.
genUnary :: Env -> IntKind -> Gen Expr
genUnary env k = do
  let t = envTarget env
  op <- elements [Neg, Plus, BitNot]
  ak <- elements [a | a <- allKinds, promote t a == k]
  Expr (TInt k) . Unary op <$> genInt env ak

-- | Shifts yield the promoted left type; the count is independent. Counts
-- are biased towards valid ones so fewer shifts need repair.
genShift :: Env -> IntKind -> Gen Expr
genShift env k = do
  let t = envTarget env
  op <- elements [Shl, Shr]
  lk <- elements [a | a <- allKinds, promote t a == k]
  let genR e =
        frequency
          [ (3, choose (0, toInteger (intBits t k) - 1) >>= genLiteralOfValue e KInt)
          , (2, genKind >>= genInt e)
          ]
  (l, r) <- genUnseqPair env (`genInt` lk) genR
  pure (Expr (TInt k) (Binary op l r))

-- | Arithmetic and bitwise operators yield the usual arithmetic conversion
-- of their operand types; @pairs@ lists the operand kinds that give @k@.
genArith :: Env -> IntKind -> [(IntKind, IntKind)] -> Gen Expr
genArith env k pairs = do
  op <- elements [Mul, Div, Mod, Add, Sub, BitAnd, BitXor, BitOr]
  (a, b) <- elements pairs
  (l, r) <-
    if op `elem` [Div, Mod]
      then (,) <$> genInt (noEffects env) a <*> genInt (noEffects env) b
      else genUnseqPair env (`genInt` a) (`genInt` b)
  pure (Expr (TInt k) (Binary op l r))

genCond :: Env -> IntKind -> [(IntKind, IntKind)] -> Gen Expr
genCond env k pairs = do
  (a, b) <- elements pairs
  c <- genKind >>= genInt env
  Expr (TInt k) <$> (Cond c <$> genInt env a <*> genInt env b)

genCompare :: Env -> Gen Expr
genCompare env = do
  op <- elements [Lt, Gt, Le, Ge, Eq, Ne]
  (l, r) <- genUnseqPair env (\e -> genKind >>= genInt e) (\e -> genKind >>= genInt e)
  pure (Expr (TInt KInt) (Binary op l r))

genLogical :: Env -> Gen Expr
genLogical env = do
  op <- elements [LogAnd, LogOr]
  Expr (TInt KInt) <$> (Binary op <$> (genKind >>= genInt env) <*> (genKind >>= genInt env))

-- Pointers (type probes only: their variables are never evaluated).

pointerTypes :: Env -> [CType]
pointerTypes env = nub [decay ty | (_, ty) <- envVars env, isPointer (decay ty)]

genPtr :: Env -> CType -> Gen Expr
genPtr env ty
  | envDepth env <= 0 = leaf
  | otherwise =
      frequency
        [ (3, leaf)
        , (2, node <$> (Binary Add <$> genPtr sub ty <*> anyInt))
        , (1, node <$> (Binary Add <$> anyInt <*> genPtr sub ty))
        , (1, node <$> (Binary Sub <$> genPtr sub ty <*> anyInt))
        , (1, node <$> (Cond <$> anyInt <*> genPtr sub ty <*> genPtr sub ty))
        , (1, node <$> (Comma <$> anyInt <*> genPtr sub ty))
        ]
  where
    sub = deeper env
    node = Expr ty
    anyInt = genKind >>= genInt sub
    leaf = elements [Expr vty (Var x) | (x, vty) <- envVars env, decay vty == ty]

genPtrDiff :: Env -> [CType] -> Gen Expr
genPtrDiff env ptrs = do
  ty <- elements ptrs
  Expr (TInt KLong) <$> (Binary Sub <$> genPtr env ty <*> genPtr env ty)

genPtrTest :: Env -> [CType] -> Gen Expr
genPtrTest env ptrs = do
  ty <- elements ptrs
  let node = Expr (TInt KInt)
  oneof
    [ node <$> (Binary <$> elements [Lt, Gt, Le, Ge, Eq, Ne] <*> genPtr env ty <*> genPtr env ty)
    , node . Unary LogNot <$> genPtr env ty
    , node <$> (Binary <$> elements [LogAnd, LogOr] <*> genPtr env ty <*> (genKind >>= genInt env))
    ]

-- | @sizeof@ of a pointer expression or of an undecayed array variable.
genSizeofPtr :: Env -> [CType] -> Gen Expr
genSizeofPtr env ptrs = do
  let arrays = [Expr ty (Var x) | (x, ty@(TArray _ _)) <- envVars env]
  operand <- if null arrays then elements ptrs >>= genPtr env else oneof [elements arrays, elements ptrs >>= genPtr env]
  pure (Expr (TInt KULong) (SizeofExpr operand))

-- Constants, values and type names.

-- | A value in [lo, hi], biased towards boundaries and powers of two.
genValueIn :: Integer -> Integer -> Gen Integer
genValueIn lo hi =
  frequency
    [ (4, elements (filter ok [0, 1, 2, 3, 7, -1, -2, lo, lo + 1, hi, hi - 1, hi `div` 2, lo `div` 2]))
    , (3, choose (max lo (-130), min hi 300))
    , (2, choose (lo, hi))
    , (2, power)
    ]
  where
    ok v = lo <= v && v <= hi
    power = do
      n <- choose (0, 64 :: Int)
      d <- elements [-1, 0, 1]
      s <- elements [1, -1]
      let v = s * 2 ^ n + d
      pure (if ok v then v else 0)

genValue :: Target -> IntKind -> Gen Integer
genValue t k = genValueIn (kindMin t k) (kindMax t k)

-- | A constant of kind @k@ (int or wider) with a random nonnegative value.
genLiteral :: Env -> IntKind -> Gen Expr
genLiteral env k = genValueIn 0 (kindMax (envTarget env) k) >>= genLiteralOfValue env k

-- | A constant of kind @k@ with value @v@, in a random radix, suffix and
-- style whose 6.4.4.1 type is exactly @k@ (decimal with the matching
-- suffix always qualifies).
genLiteralOfValue :: Env -> IntKind -> Integer -> Gen Expr
genLiteralOfValue env k v = do
  let cfg = envConfig env
      radixes = [Decimal, Octal, Hex] ++ [Bin | cfgBinaryConstants cfg]
      options =
        [ (r, s)
        | r <- radixes
        , u <- [False, True]
        , l <- [NoLong, Long, LongLong]
        , let s = Suffix u l
        , literalKind (envTarget env) r s v == Just k
        ]
  (radix, suf) <- elements options
  style <-
    LiteralStyle
      <$> arbitrary
      <*> arbitrary
      <*> arbitrary
      <*> arbitrary
      <*> ( if cfgDigitSeparators cfg
              then frequency [(6, pure []), (1, resize 3 (listOf1 (choose (1, 24))))]
              else pure []
          )
  pure (Expr (TInt k) (Lit (spellLiteral style radix suf v)))

-- | A specifier list for a kind: one of its multisets, shuffled.
genSpelling :: IntKind -> Gen [String]
genSpelling k = elements (kindSpellings k) >>= shuffle

-- | A complete object type: integers, pointers and arrays, nested up to
-- @depth@ derivations.
genObjectType :: Int -> Gen CType
genObjectType depth
  | depth <= 0 = TInt <$> genKind
  | otherwise =
      frequency
        [ (6, TInt <$> genKind)
        , (2, TPtr <$> genObjectType (depth - 1))
        , (2, TArray <$> genObjectType (depth - 1) <*> choose (1, 6))
        ]

genTypeName :: Int -> Gen TypeName
genTypeName depth = do
  ty <- genObjectType depth
  ws <- genSpelling (base ty)
  pure (TypeName ws ty)
  where
    base = \case
      TInt k -> k
      TPtr ty -> base ty
      TArray ty _ -> base ty
