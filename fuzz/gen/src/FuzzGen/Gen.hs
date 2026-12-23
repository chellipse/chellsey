-- | The type-directed expression generator: @genExpr env ty@ produces an
-- expression whose value type is @ty@, choosing only among the productions
-- that C's typing rules say yield @ty@. Each node is annotated with the
-- type that was asked for; the type checker later verifies the claim.
module FuzzGen.Gen
  ( GenConfig (..)
  , defaultConfig
  , Env (..)
  , genExpr
  , genPtrTarget
  , genKind
  , genValueIn
  , genValue
  , genLiteral
  , genLiteralOfValue
  , genSpelling
  , genObjectType
  , genTypeName
  , pointerTypes
  , genStructType
  , genStructTypeWithFp
  , genStructValue
  , fieldsOf
  , memberBases
  , pointeeOf
  , hasStructTarget
  , withoutPtrCalls
  , containsPtrCall
  , genDimIndex
  )
where

import Control.Monad (forM)
import Data.List (isInfixOf, nub)
import FuzzGen.Build (binary, castExpr, constExpr, lit)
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
  , envAllowDeref :: Bool
  , envFuncs :: [(String, FuncSig)]
  , envDepth :: Int
  , envCallBudget :: Int
  , envNoIndirectWrites :: [String]
  , envAllFuncs :: [(String, FuncSig)]
  }

deeper :: Env -> Env
deeper env = env {envDepth = envDepth env - 1}

noEffects :: Env -> Env
noEffects env = env {envAllowEffects = False}

-- | Only callees with all-integer parameters and no global writes: such
-- calls cannot store through a pointer into the caller nor modify any
-- global, so they are effect-free observations.
withoutPtrCalls :: Env -> Env
withoutPtrCalls env = env {envFuncs = [(f, s) | (f, s) <- envFuncs env, all isIntTy (fsParams s), null (fsWrites s)]}
  where
    isIntTy = \case
      TInt _ -> True
      _ -> False

-- | Does the expression call a function with a pointer parameter (hence
-- possibly storing through it into a caller object)? Indirect calls count
-- (their target is unknown, so any pointer argument qualifies).
containsPtrCall :: Env -> Expr -> Bool
containsPtrCall env e =
  any
    ( \f -> case lookup f (envFuncs env) of
        Just sig -> any isPtrTy (fsParams sig)
        Nothing -> False
    )
    (callsOf e)
    || any (\(_, Expr _ n) -> case n of IndirectCall _ args -> any (isPtrTy . decay . exprType) args; _ -> False) (universe e)
  where
    isPtrTy = \case
      TPtr _ -> True
      _ -> False

-- | Global variables written by calls inside the expression (transitively,
-- via 'fsWrites'): the unsequenced other side must not use them at all.
callGlobalWriteVars :: Env -> Expr -> [String]
callGlobalWriteVars env e =
  nub
    ([w | (_, Expr _ (Call f _)) <- universe e, Just sig <- [lookup f (envFuncs env)], w <- fsWrites sig]
       ++ [w | (_, Expr _ (IndirectCall _ _)) <- universe e, (_, sig) <- envFuncs env, w <- fsWrites sig])

-- | Variables occurring in pointer arguments of pointer-parameter calls
-- inside the expression: the callee may write the objects they denote
-- (for @&x@, @x@ itself), so the unsequenced other side must not use them.
ptrCallArgVars :: Env -> Expr -> [String]
ptrCallArgVars env e =
  nub
    ([ v
     | (_, Expr _ (Call f args)) <- universe e
     , Just sig <- [lookup f (envFuncs env)]
     , any isPtrTy (fsParams sig)
     , arg <- args
     , isPtrTy (decay (exprType arg))
     , v <- varsOf arg
     ]
       ++ [v | (_, Expr _ (IndirectCall _ args)) <- universe e, arg <- args, isPtrTy (decay (exprType arg)), v <- varsOf arg])
  where
    isPtrTy = \case
      TPtr _ -> True
      _ -> False

-- | The environment for the unsequenced other operand of @a@ (see
-- 'genUnseqPair'): no effects, none of @a@'s written variables, and if @a@
-- may store through a pointer then no array/pointer variable at all (its
-- pointee is unknown here), and no dereference.
otherSideEnv :: Env -> Expr -> Env
otherSideEnv env a =
  let e1 = noEffects (excludeVars (writesOf a ++ ptrCallArgVars env a ++ callGlobalWriteVars env a) env)
      dropObjVars e =
        e
          { envVars = [(x, ty) | (x, ty) <- envVars e, not (isObjVar ty)]
          , envMutable = [(x, k) | (x, k) <- envMutable e, x `elem` map fst (envVars e)]
          }
      isObjVar = \case
        TInt _ -> False
        _ -> True
   in if containsPtrCall env a
        then (dropObjVars e1) {envAllowDeref = False}
        else e1

-- | Arrays (any depth) in the environment whose element kind is the given one,
-- with their dimension lengths.
arraysOfKind :: Env -> IntKind -> [(String, [Integer])]
arraysOfKind env k =
  [(a, arrayDims ty) | (a, ty) <- envVars env, not (null (arrayDims ty)), baseKindOfC ty == Just k]

-- | @(unsigned long long)e % d@: always in [0, d), whatever e's value.
wrapIndexExpr :: Target -> Integer -> Expr -> Expr
wrapIndexExpr t d e = binary t Mod (castExpr KULLong e) (constExpr t KULLong d)

excludeVars :: [String] -> Env -> Env
excludeVars ws env =
  env
    { envVars = filter ((`notElem` ws) . fst) (envVars env)
    , envMutable = filter ((`notElem` ws) . fst) (envMutable env)
    , envAllowDeref = null ws && envAllowDeref env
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
    callable = if envAllowEffects env then envFuncs env else envFuncs (withoutPtrCalls env)
    satCallable = [(f, sig) | (f, sig) <- callable, all paramSat (fsParams sig)]
    paramSat (TPtr (TInt pk)) = hasPtrTarget env pk
    paramSat (TPtr sty) = hasStructTarget env sty
    paramSat (TInt _) = True
    paramSat sty = isStructUnion sty && hasStructTarget env sty
    matchingFuncs = [(f, sig) | (f, sig) <- satCallable, fsRet sig == ty]
    fpCands = [(c, r, ps) | (c, r, ps) <- fpCalleeCandidates env k, all (paramSatFor env) ps]
    castableFuncs = [(f, sig) | (f, sig) <- satCallable, case fsRet sig of TInt _ -> True; _ -> False]
    canCall = envCallBudget env > 0 && not (null satCallable)
    eff = envAllowEffects env
    mutK = [x | (x, k') <- envMutable env, k' == k]
    arrsK = arraysOfKind env k
    ptrsK = [p | (p, TPtr (TInt k')) <- envVars env, k' == k]
    memberReads = memberCandidates env k
    canDeref = envAllowDeref env && (not (null ptrsK) || not (null arrsK) || not (null mutK))
    productions =
      [ (3, leafInt env k)
      , (3, castFrom sub k)
      , (if eff then 3 else 1, Expr ty <$> (Comma <$> (genKind >>= genInt sub) <*> genInt sub k))
      , (if eff && not (null mutK) then 3 else 0, genIncDec mutK k)
      , (if eff && not (null mutK) then 4 else 0, genCompound sub mutK k)
      , (if eff && not (null mutK) then 2 else 0, genAssignExpr sub mutK k)
      , (if not (null arrsK) then 4 else 0, genIndex sub arrsK k)
      , (if null memberReads then 0 else 3, genMember memberReads)
      , (if canDeref then 4 else 0, genDeref sub ptrsK arrsK mutK k)
      , (if canCall && not (null matchingFuncs) then 5 else 0, genCall sub matchingFuncs)
      , (if eff && envCallBudget env > 0 && not (null fpCands) then 3 else 0, genIndirectCall sub fpCands)
      , (if canCall && null matchingFuncs && not (null castableFuncs) then 2 else 0, genCastCall sub k castableFuncs)
      , (if promoted then 2 else 0, genUnary sub k)
      , (if promoted then 2 else 0, genShift sub k)
      , (if null pairs then 0 else 6, genArith sub k pairs)
      , (if null pairs then 0 else if eff then 3 else 2, genCond sub k pairs)
      , (if k == KInt then 3 else 0, genCompare sub)
      , (if k == KInt then if eff then 3 else 1 else 0, genLogical sub)
      , (if k == KInt then 1 else 0, node . Unary LogNot <$> (genKind >>= genInt sub))
      , (if k == KULong then 1 else 0, node . SizeofType <$> genTypeName 2)
      , (if k == KULong then 1 else 0, node . SizeofExpr <$> (genKind >>= genSizeofOperand (noEffects sub)))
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
    arrsK = arraysOfKind env k
    ptrsK = [p | (p, TPtr (TInt k')) <- envVars env, k' == k]
    memReads = memberCandidates env k
    choices =
      [ (if null vars then 0 else 3, elements vars)
      , (if null memReads then 0 else 1, genMember memReads)
      , (if envAllowEffects env && not (null mutK) then 1 else 0, genIncDec mutK k)
      , (if envAllowEffects env && not (null mutK) then 1 else 0, genAssignExpr env mutK k)
      , (if not (null arrsK) then 1 else 0, leafIndex arrsK)
      , (if envAllowDeref env && not (null ptrsK) then 1 else 0, leafDeref ptrsK)
      , (if isLiteralKind k then 2 else 0, genLiteral env k)
      , (if isLiteralKind k then 0 else 1, castLiteral)
      ]
    leafIndex as = do
      (a, dims) <- elements as
      idxs <- mapM (\d -> choose (0, d - 1) >>= genLiteralOfValue env KInt) dims
      pure (Expr (TInt k) (Index (Expr (arrayTyOf k dims) (Var a)) dims idxs))
    leafDeref ps = do
      p <- elements ps
      pure (Expr (TInt k) (Deref (Expr (TPtr (TInt k)) (Var p))))
    -- No constant has a type below int: spell one as a cast, sometimes of
    -- a value outside the target's range (an implementation-defined but
    -- well-defined conversion).
    castLiteral = do
      v <- frequency [(4, genValueIn 0 (kindMax t k)), (1, genValueIn 0 (kindMax t KInt))]
      e <- genLiteralOfValue env KInt v
      tn <- genSpelling k
      pure (Expr (TInt k) (Cast (TypeName tn (TInt k)) e))

-- | Replace oversized literal magnitudes by 0 (keeping the literal's
-- kind). Index expressions in never-evaluated code (untaken switch cases
-- or if-arms, which the repair pass does not visit) are not wrapped into
-- range; a huge constant index into a global array makes clang's linker
-- reject the program (PC-relative relocation out of range, probed), so
-- generated indices stay small enough to link everywhere. Evaluated
-- indices are still wrapped by the repair pass as before.
clampLitMagnitudes :: Target -> Expr -> Expr
clampLitMagnitudes t = go
  where
    go e@(Expr _ node) = case node of
      Lit s -> case literalTypeOf t s of
        Just (v, k) | abs v > 1000000 && isLiteralKind k -> lit t k 0
        _ -> e
      _ -> withChildren e (map go (children e))

-- | A random index expression for a dimension of length @d@: often a
-- literal in range, sometimes a loop variable or arbitrary small
-- expression (the repair pass wraps those into range when needed).
genDimIndex :: Env -> Integer -> Gen Expr
genDimIndex env d = do
  let pureEnv = noEffects env
      loopVars = [Expr (TInt KInt) (Var v) | (v, TInt KInt) <- envVars env, "k" `isInfixOf` v]
  frequency $
    filter
      ((> 0) . fst)
      [ (3, choose (0, d - 1) >>= genLiteralOfValue pureEnv KInt)
      , (if null loopVars then 0 else 3, elements loopVars)
      , (2, clampLitMagnitudes (envTarget env) <$> (genKind >>= genInt pureEnv {envDepth = min (envDepth pureEnv) 1}))
      ]

genIndex :: Env -> [(String, [Integer])] -> IntKind -> Gen Expr
genIndex env arrsK k = do
  (a, dims) <- elements arrsK
  idxs <- mapM (genDimIndex env) dims
  pure (Expr (TInt k) (Index (Expr (arrayTyOf k dims) (Var a)) dims idxs))

-- | The (possibly nested) array type for an element kind and dimensions.
arrayTyOf :: IntKind -> [Integer] -> CType
arrayTyOf k dims = foldr (\n acc -> TArray acc n) (TInt k) dims

-- | A wrapped index into a dimension: in [0, d) for every value of the
-- raw expression, so pointer arithmetic built on it stays in the object.
genWrappedIndex :: Env -> Integer -> Gen Expr
genWrappedIndex env d = do
  let t = envTarget env
      pureEnv = noEffects env
  raw <-
    frequency
      [ (2, choose (0, d - 1) >>= genLiteralOfValue pureEnv KInt)
      , (2, genKind >>= genInt pureEnv {envDepth = min (envDepth pureEnv) 1})
      ]
  pure (wrapIndexExpr t d raw)

-- | A pointer to an element of the named array: @a + (raw % n)@ for a
-- one-dimensional array, @(a + (raw % n1)) + (raw % n2)@ (via the row)
-- for a two-dimensional one. Always within the object.
arrayElemPtr :: Env -> IntKind -> (String, [Integer]) -> Gen Expr
arrayElemPtr env k (a, dims) = case dims of
  [n] -> do
    idx <- genWrappedIndex env n
    pure (Expr (TPtr (TInt k)) (Binary Add (Expr (TArray (TInt k) n) (Var a)) idx))
  [n1, n2] -> do
    i <- genWrappedIndex env n1
    j <- genWrappedIndex env n2
    pure (Expr (TPtr (TInt k)) (Binary Add (Expr (TArray (TInt k) n2) (Index (Expr (arrayTyOf k [n1, n2]) (Var a)) [n1, n2] [i])) j))
  _ -> error ("arrayElemPtr: unsupported dims " ++ show dims)

genDeref :: Env -> [String] -> [(String, [Integer])] -> [String] -> IntKind -> Gen Expr
genDeref env ptrsK arrsK mutK k = do
  let ty = TInt k
      pty = TPtr ty
      pureEnv = noEffects env
      condPtr = do
        c <- genKind >>= genInt pureEnv {envDepth = min (envDepth pureEnv) 1}
        p1 <- elements ptrsK
        p2 <- elements ptrsK
        pure (Expr pty (Cond c (Expr pty (Var p1)) (Expr pty (Var p2))))
      choices =
        filter
          ((> 0) . fst)
          [ (if null ptrsK then 0 else 5, Expr pty . Var <$> elements ptrsK)
          , (if length ptrsK < 2 then 0 else 2, condPtr)
          , (if null arrsK then 0 else 3, arrayElemPtr env k =<< elements arrsK)
          , (if null mutK then 0 else 1, (\x -> Expr pty (AddrOf (Expr (TInt k) (Var x)))) <$> elements mutK)
          ]
  pe <- frequency choices
  pure (Expr ty (Deref pe))

-- | Is there any object of element kind @k@ a read-free pointer could be
-- formed to (exactly the targets 'genPtrTargetPure' can pick: a non-loop
-- scalar variable, a 1-D/2-D array decay or its first row, or a pointer
-- variable)? Call arguments are generated read-free, so the call
-- feasibility predicate must match this, not the wider 'genPtrTarget'
-- targets (which include loop variables a callee must never store to).
hasPtrTarget :: Env -> IntKind -> Bool
hasPtrTarget env k =
  any (\(x, ty) -> case ty of TInt k' -> k' == k && not (isLoopVarName x); _ -> False) (envVars env)
    || any (\(_, ty) -> baseKindOfC ty == Just k && length (arrayDims ty) `elem` [1, 2]) (envVars env)
    || any (\(_, ty) -> ty == TPtr (TInt k)) (envVars env)

-- | Generate a guaranteed-dereferenceable pure pointer expression of type
-- @TInt k *@: address of a mutable scalar, decay of a one-dimensional
-- array, a wrapped offset into any array, or an existing pointer variable
-- (all pointer variables always hold a valid in-object pointer here).
genPtrTarget :: Env -> IntKind -> Gen Expr
genPtrTarget env k = do
  let ty = TInt k
      pty = TPtr ty
      scalars = [x | (x, k') <- envMutable env, k' == k]
      scalarsAll = [x | (x, TInt k') <- envVars env, k' == k, not (isLoopVarName x)]
      arrs = arraysOfKind env k
      arrs1 = [(a, n) | (a, [n]) <- arrs]
      ptrs = [p | (p, TPtr (TInt k')) <- envVars env, k' == k]
      choices =
        filter
          ((> 0) . fst)
          [ (if null scalars then 0 else 4, (\x -> Expr pty (AddrOf (Expr (TInt k) (Var x)))) <$> elements scalars)
          , (if null scalars && not (null scalarsAll) then 1 else 0, (\x -> Expr pty (AddrOf (Expr (TInt k) (Var x)))) <$> elements scalarsAll)
          , (if null arrs1 then 0 else 3, do (a, n) <- elements arrs1; pure (Expr (TArray ty n) (Var a)))
          , (if null arrs then 0 else 3, arrayElemPtr env k =<< elements arrs)
          , (if null ptrs then 0 else 2, Expr pty . Var <$> elements ptrs)
          ]
  frequency choices

-- | Generator loop variables are named @k<N>@ or @f<I>k<N>@; never form a
-- pointer to one (a callee storing through it would change trip counts
-- the counted-loop interpreter does not model).
isLoopVarName :: String -> Bool
isLoopVarName n =
  let r = reverse n
      ds = dropWhile (\c -> c >= '0' && c <= '9') r
   in case ds of
       (c : _) -> length ds < length n && c == 'k'
       [] -> False

-- | A read-free pointer of type @TInt k *@: address of any scalar of kind
-- @k@, decay of a 1-D array, literal first row of a 2-D array, or an
-- existing pointer variable. Used for call arguments in unsequenced
-- positions, where the usual targets may all have been excluded.
genPtrTargetPure :: Env -> IntKind -> Gen Expr
genPtrTargetPure env k = do
  let ty = TInt k
      pty = TPtr ty
      scalarsAll = [x | (x, TInt k') <- envVars env, k' == k, not (isLoopVarName x)]
      arrs1 = [(a, n) | (a, [n]) <- arraysOfKind env k]
      arrs2 = [(a, n1, n2) | (a, [n1, n2]) <- arraysOfKind env k]
      ptrs = [p | (p, TPtr (TInt k')) <- envVars env, k' == k]
      choices =
        filter
          ((> 0) . fst)
          [ (if null scalarsAll then 0 else 4, (\x -> Expr pty (AddrOf (Expr (TInt k) (Var x)))) <$> elements scalarsAll)
          , (if null arrs1 then 0 else 3, do (a, n) <- elements arrs1; pure (Expr (TArray ty n) (Var a)))
          , ( if null arrs2 then 0 else 2
            , do
                (a, n1, n2) <- elements arrs2
                idx <- genLiteralOfValue (noEffects env) KInt 0
                pure (Expr (TArray ty n2) (Index (Expr (arrayTyOf k [n1, n2]) (Var a)) [n1, n2] [idx]))
            )
          , (if null ptrs then 0 else 2, Expr pty . Var <$> elements ptrs)
          ]
  frequency choices

-- | A random struct/union type: 2-4 fields of integer, small array, nested
-- struct/union types (depth-limited). Field names are a, b, c, d.
genStructType :: Int -> Gen CType
genStructType depth = genStructTypeD [] False depth

-- | Like 'genStructType', but fields may also be function pointers to
-- the given signatures (used for main's struct types, whose function
-- pointer fields are initialized from those very functions).
genStructTypeWithFp :: [FuncSig] -> Int -> Gen CType
genStructTypeWithFp sigs depth = genStructTypeD sigs False depth

genStructTypeD :: [FuncSig] -> Bool -> Int -> Gen CType
genStructTypeD fpSigs denyBool0 depth = do
  isUnion <- frequency [(3, pure False), (1, pure True)]
  let denyBool = denyBool0 || isUnion
  n <- choose (2, 4 :: Int)
  fields <- forM (take n (map (: "") ['a' ..])) $ \nm -> do
    fty <- genFieldType denyBool (depth - 1)
    pure (nm, fty)
  pure (if isUnion then TUnion fields else TStruct fields)
  where
    -- No _Bool members in unions: reading one after writing another member
    -- can load a non-0/1 byte, which gcc's UBSan traps (our byte model
    -- would read it back defined). In structs a _Bool field is only ever
    -- written through _Bool stores, so it stays canonical.
    genKindFor denyBool = frequency [(1, pure k) | k <- allKinds, not denyBool || k /= KBool]
    -- Bit-field kinds we generate: no unsigned long/long long (gcc's load
    -- sign-extension quirk for wide unsigned bit-fields, probed), _Bool
    -- only width 1, widths 1..63 and at most the declared type's width.
    genBitField denyBool = do
      k <- elements [k | k <- [KBool, KChar, KSChar, KUChar, KShort, KUShort, KInt, KUInt, KLong, KLLong], not denyBool || k /= KBool]
      w <- if k == KBool then pure 1 else choose (1, min 63 (toInteger (intBits x86_64 k)))
      pure (TBitField (TInt k) w)
    genFpField = do
      sig <- elements fpSigs
      pure (TFunPtr (fsRet sig) (fsParams sig))
    genFieldType denyBool d
      | d <= 0 = frequency ([(5, TInt <$> genKindFor denyBool), (2, genBitField denyBool)] ++ fpChoices)
      | otherwise =
          frequency
            ( [ (5, TInt <$> genKindFor denyBool)
              , (2, genBitField denyBool)
              , (1, do ek <- genKindFor denyBool; n <- choose (2, 4); pure (TArray (TInt ek) n))
              , (1, genStructTypeD fpSigs denyBool d)
              ]
                ++ fpChoices
            )
      where
        -- No function-pointer members in unions (denyBool is set there):
        -- later member writes would overwrite the encoded pointer bytes
        -- with unrelated data, and reading the pointer back would decode
        -- garbage (the same reason _Bool members are excluded).
        fpChoices = [(1, genFpField) | not (null fpSigs), not denyBool]

fieldsOf :: CType -> [(String, CType)]
fieldsOf = \case
  TStruct fs -> fs
  TUnion fs -> fs
  _ -> []

-- | Bases for member access in this environment: struct/union variables,
-- pointers to them, elements of struct arrays, and nested struct fields.
memberBases :: Env -> [(Expr, CType)]
memberBases env =
  [ (Expr ty (Var x), ty) | (x, ty) <- envVars env, isStructUnion ty ]
    ++ [(Expr (TPtr ty) (Var x), TPtr ty) | (x, TPtr ty) <- envVars env, isStructUnion ty]
    ++ [ (Expr sty (Index (Expr (TArray sty n) (Var a)) [n] [lit (envTarget env) KInt 0]), sty)
       | (a, TArray sty n) <- envVars env, isStructUnion sty
       ]
    ++ [ (Expr fty (Member (Expr ty (Var x)) f), fty)
       | (x, ty) <- envVars env, isStructUnion ty, (f, fty) <- fieldsOf ty, isStructUnion fty
       ]

pointeeOf :: CType -> CType
pointeeOf (TPtr sty) = sty
pointeeOf sty = sty

-- | (base, field, value kind) triples whose field reads as kind @k@
-- (bit-fields read as their promoted kind). Arrow bases are dereferences,
-- so they are only offered where dereference is allowed.
memberCandidates :: Env -> IntKind -> [(Expr, String, IntKind)]
memberCandidates env k =
  [ (base, f, fk)
  | (base, bty) <- memberBases env
  , (f, fty) <- fieldsOf (pointeeOf bty)
  , Just fk <- [fieldValueKind (envTarget env) fty]
  , fk == k
  , envAllowDeref env || not (isPtrTy bty)
  ]
  where
    isPtrTy = \case
      TPtr _ -> True
      _ -> False

genMember :: [(Expr, String, IntKind)] -> Gen Expr
genMember cands = do
  (base, f, k) <- elements cands
  pure (Expr (TInt k) (Member base f))

-- | A struct/union value of exactly type @sty@: a variable, a nested
-- member, an array element, or (budget permitting) a call returning it.
genStructValue :: Env -> CType -> Gen Expr
genStructValue env sty = do
  let t = envTarget env
      bases =
        [Expr sty (Var x) | (x, ty) <- envVars env, ty == sty]
          ++ [Expr sty (Deref (Expr (TPtr sty) (Var x))) | (x, ty) <- envVars env, ty == TPtr sty]
          ++ [ Expr sty (Member (Expr ty (Var x)) f)
             | (x, ty) <- envVars env, isStructUnion ty, (f, fty) <- fieldsOf ty, fty == sty
             ]
          ++ [ Expr sty (Index (Expr (TArray sty n) (Var a)) [n] [lit t KInt 0])
             | (a, TArray ety n) <- envVars env, ety == sty
             ]
      calls = [(f, sig) | (f, sig) <- envFuncs env, fsRet sig == sty, all paramSat (fsParams sig)]
      paramSat (TPtr (TInt pk)) = hasPtrTarget env pk
      paramSat (TPtr sty') = hasStructTarget env sty'
      paramSat (TInt _) = True
      paramSat sty' = isStructUnion sty' && hasStructTarget env sty'
  frequency $
    filter
      ((> 0) . fst)
      [ (if null bases then 0 else 3, elements bases)
      , (if envCallBudget env > 0 && not (null calls) then 2 else 0, genCall env calls)
      ]

isPtrOrStruct :: CType -> Bool
isPtrOrStruct = \case
  TPtr _ -> True
  sty -> isStructUnion sty

hasStructTarget :: Env -> CType -> Bool
hasStructTarget env sty =
  any (\(_, ty) -> ty == sty) (envVars env)
    || any (\(_, ty) -> ty == TPtr sty) (envVars env)
    || any (\(_, ty) -> case ty of TArray e _ -> e == sty; _ -> False) (envVars env)

-- | Can a read-free argument of this type be formed in the given (possibly
-- narrowed) environment, by a variable/array/pointer base alone (no call)?
argSatIn :: Env -> CType -> Bool
argSatIn e = \case
  TInt _ -> True
  TPtr (TInt pk) -> hasPtrTarget e pk
  TPtr sty -> hasStructTarget e sty
  sty -> isStructUnion sty && hasStructValueTarget e sty

-- | A struct value base in the environment: a variable, a pointer's
-- pointee, a nested member, or an array element (the bases of
-- 'genStructValue', minus the call alternative).
hasStructValueTarget :: Env -> CType -> Bool
hasStructValueTarget e sty =
  any (\(_, ty) -> ty == sty) (envVars e)
    || any (\(_, ty) -> ty == TPtr sty) (envVars e)
    || any (\(_, ty) -> isStructUnion ty && any (\(_, fty) -> fty == sty) (fieldsOf ty)) (envVars e)
    || any (\(_, ty) -> case ty of TArray ety _ -> ety == sty; _ -> False) (envVars e)

genIncDec :: [String] -> IntKind -> Gen Expr
genIncDec mutK k =
  Expr (TInt k) <$> (IncDec <$> elements [Pre, Post] <*> elements [Inc, Dec] <*> elements mutK)

-- | A plain assignment expression @(x = e)@: a side effect like ++/--
-- (only in effectful envs, pure rhs), so it lands in the sequenced
-- positions -- comma operands, ?: arms and condition, call arguments --
-- through the ordinary productions that contain it.
genAssignExpr :: Env -> [String] -> IntKind -> Gen Expr
genAssignExpr env mutK k = do
  x <- elements mutK
  rhs <- genKind >>= genInt (noEffects env)
  pure (Expr (TInt k) (Assign x rhs))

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
          b <- gB (otherEnv a)
          pure (a, b)
        2 -> do
          b <- gB env
          a <- gA (otherEnv b)
          pure (a, b)
        _ -> (,) <$> gA (noEffects env) <*> gB (noEffects env)
  where
    otherEnv = otherSideEnv env

castFrom :: Env -> IntKind -> Gen Expr
castFrom env k = do
  a <- genKind >>= genInt env
  tn <- genSpelling k
  pure (Expr (TInt k) (Cast (TypeName tn (TInt k)) a))

-- | Can an argument of this type be generated in this environment?
paramSatFor :: Env -> CType -> Bool
paramSatFor env (TPtr (TInt pk)) = hasPtrTarget env pk
paramSatFor env (TPtr sty) = hasStructTarget env sty
paramSatFor env (TInt _) = True
paramSatFor env sty = isStructUnion sty && hasStructTarget env sty

genCall :: Env -> [(String, FuncSig)] -> Gen Expr
genCall env fs0 = do
  let fs = [(f, sig) | (f, sig) <- fs0, all (paramSatFor env) (fsParams sig)]
  (f, FuncSig ret ps _) <- elements fs
  let argDepth = if length ps > 4 then min (envDepth env) 1 else min (envDepth env) 2
      argEnv = env {envDepth = argDepth, envCallBudget = envCallBudget env - 1}
  args <- genCallArgs argEnv ps
  pure (Expr ret (Call f args))

genCallArg :: Env -> CType -> Gen Expr
genCallArg aenv (TInt pk) = do
  ak <- frequency [(1, pure pk), (1, genKind)]
  genInt aenv ak
genCallArg aenv (TPtr (TInt pk)) = genPtrTargetPure aenv pk
genCallArg aenv (TPtr sty) = genStructPtrArg aenv sty
genCallArg aenv sty = genStructValue aenv sty

genStructPtrArg :: Env -> CType -> Gen Expr
genStructPtrArg aenv sty = do
  let cands =
        [Expr (TPtr sty) (Var x) | (x, ty) <- envVars aenv, ty == TPtr sty]
          ++ [Expr (TPtr sty) (AddrOf (Expr sty (Var x))) | (x, ty) <- envVars aenv, ty == sty]
          ++ [Expr sty (Var a) | (a, TArray ety _) <- envVars aenv, ety == sty]
  elements cands

genCallArgs :: Env -> [CType] -> Gen [Expr]
genCallArgs _ [] = pure []
genCallArgs aenv ps
  | not (envAllowEffects aenv) = mapM (genCallArg (noEffects aenv)) ps
  | otherwise = do
      effIdx <- frequency [(2, pure (-1)), (1, choose (0, length ps - 1))]
      if effIdx < 0
        then mapM (genCallArg (noEffects aenv)) ps
        else do
          effArg <- genCallArg aenv (ps !! effIdx)
          let otherEnv = otherSideEnv aenv effArg
              -- Pointer/struct arguments are read-free formations; generate
              -- them from the full environment (pure choices only), but
              -- still excluding variables the effectful arg may write.
              excluded = writesOf effArg ++ ptrCallArgVars aenv effArg ++ callGlobalWriteVars aenv effArg
              ptrEnv =
                aenv
                  { envAllowEffects = False
                  , envMutable = []
                  , envAllowDeref = False
                  , envVars = [(v, ty) | (v, ty) <- envVars aenv, v `notElem` excluded]
                  }
              -- The narrowed environments may have excluded the only
              -- target of some other argument (e.g. the effectful arg
              -- writes the sole scalar a pointer argument could point
              -- at): fall back to all-pure arguments, which the
              -- caller's feasibility predicate covers, instead of
              -- generating from an empty choice list.
              envFor pty = if isPtrOrStruct pty then ptrEnv else otherEnv
              satOther =
                all
                  (\(i, pty) -> i == effIdx || argSatIn (envFor pty) pty)
                  (zip [0 ..] ps)
          if satOther
            then
              mapM
                ( \(i, pty) ->
                    if i == effIdx
                      then pure effArg
                      else genCallArg (envFor pty) pty
                )
                (zip [0 ..] ps)
            else mapM (genCallArg (noEffects aenv)) ps

-- | An indirect call through a callee of this signature may only be
-- generated if every possible target (matching signature in the
-- environment) avoids writing the banned variables: unlike direct
-- calls it cannot be filtered by withoutPtrCalls, so assignment-RHS
-- environments ban the vars the store's sequencing must not disturb
-- (the assignment target / index variables).
indirectOkFor env ret ps =
  all (\sig -> null [w | w <- fsWrites sig, w `elem` envNoIndirectWrites env])
    [sig | (_, sig) <- allFuncsOf env, fsRet sig == ret, fsParams sig == ps]
  where
    -- The unfiltered function list: withoutPtrCalls filters envFuncs, and
    -- a target filtered out there can still be called indirectly, so the
    -- ban must be checked against every function.
    allFuncsOf e = if null (envAllFuncs e) then envFuncs e else envAllFuncs e

-- | Function-pointer callees of return kind @k@ in this environment:
-- function-pointer variables, function-pointer struct/union members,
-- and elements of function-pointer arrays. Arrow bases are dereferences
-- and are only offered where dereference is allowed.
fpCalleeCandidates :: Env -> IntKind -> [(Expr, CType, [CType])]
fpCalleeCandidates env k =
  [ (Expr ty (Var x), ret, ps)
  | (x, ty@(TFunPtr ret ps)) <- envVars env
  , ret == TInt k
  , indirectOkFor env ret ps
  ]
    ++ [ (Expr (TFunPtr ret ps) (Member base f), ret, ps)
       | (base, bty) <- memberBases env
       , (f, TFunPtr ret ps) <- fieldsOf (pointeeOf bty)
       , ret == TInt k
       , indirectOkFor env ret ps
       , case bty of TPtr _ -> envAllowDeref env; _ -> True
       ]
    ++ [ (Expr (TFunPtr ret ps) (Index (Expr (TArray (TFunPtr ret ps) n) (Var a)) [n] [lit (envTarget env) KInt j]), ret, ps)
       | (a, TArray (TFunPtr ret ps) n) <- envVars env
       , ret == TInt k
       , indirectOkFor env ret ps
       , j <- [0 .. n - 1]
       ]

-- | A call through a function-pointer callee: arguments are generated
-- exactly as for a direct call.
genIndirectCall :: Env -> [(Expr, CType, [CType])] -> Gen Expr
genIndirectCall env cands0 = do
  let cands = [(c, r, ps) | (c, r, ps) <- cands0, all (paramSatFor env) ps]
  (callee, ret, ps) <- elements cands
  let argDepth = if length ps > 4 then min (envDepth env) 1 else min (envDepth env) 2
      argEnv0 = env {envDepth = argDepth, envCallBudget = envCallBudget env - 1}
      -- An arrow callee reads the pointer field through a dereference
      -- unsequenced with the arguments: keep the arguments pure then.
      isArrow = case exprNode callee of
        Member base _ -> case decay (exprType base) of TPtr _ -> True; _ -> False
        _ -> False
      argEnv = if isArrow then noEffects argEnv0 else argEnv0
  args <- genCallArgs argEnv ps
  pure (Expr ret (IndirectCall callee args))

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

-- | The environment with every struct/union source variable removed, so
-- no member read (and in particular no bit-field read) can be formed.
-- Used for shift left operands: gcc's UBSan validates a shift count
-- against a bit-field's width rather than its promoted type's width
-- (probed: @(bf >> 63)@ on a 59-bit @long long@ bit-field is reported
-- by gcc -fsanitize=undefined even though 63 < 64), including through
-- a @+0@, so the generator never shifts a bit-field value at all.
withoutStructVars :: Env -> Env
withoutStructVars env =
  env {envVars = [(x, ty) | (x, ty) <- envVars env, memberFree ty], envMutable = [(x, k) | (x, k) <- envMutable env, x `elem` map fst (envVars env)]}
  where
    memberFree = \case
      TStruct _ -> False
      TUnion _ -> False
      TPtr e -> memberFree e
      TArray e _ -> memberFree e
      TInt _ -> True
      TFunPtr _ _ -> False
      TBitField _ _ -> False

-- | Shifts yield the promoted left type; the count is independent. Counts
-- are biased towards valid ones so fewer shifts need repair. The left
-- operand is generated without struct/union variables (see
-- 'withoutStructVars').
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
  (l, r) <- genUnseqPair env (\e -> genInt (withoutStructVars e) lk) genR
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
pointerTypes env = nub [decay ty | (_, ty) <- envVars env, isScalarPtr (decay ty)]
  where
    isScalarPtr = \case
      TPtr (TInt _) -> True
      _ -> False

-- | A pair of pointers into the *same* object (same array with two wrapped
-- offsets, same row of a 2-D array, address of the same scalar twice, or
-- the same pointer variable twice): subtraction and relational comparison
-- between them are defined. Pointer variables always hold a valid
-- in-object pointer in generated programs, and the same variable compared
-- with itself is trivially in-bounds.
sameBasePair :: Env -> IntKind -> Gen (Expr, Expr)
sameBasePair env k = do
  let ty = TInt k
      pty = TPtr ty
      arrs = arraysOfKind env k
      scalars = [x | (x, k') <- envVarsFrom env, k' == k]
      ptrVars = [p | (p, TPtr (TInt k')) <- envVars env, k' == k]
      opts :: [(Int, Gen (Expr, Expr))]
      opts =
        filter
          ((> 0) . fst)
          [ (if null arrs then 0 else 3, do (a, dims) <- elements arrs; pairForArray a dims)
          , (if null scalars then 0 else 1, do x <- elements scalars; pure (addr x, addr x))
          , (if null ptrVars then 0 else 1, do p <- elements ptrVars; pure (Expr pty (Var p), Expr pty (Var p)))
          ]
  (gen, _) <- elements [(g, w) | (w, g) <- opts]
  gen
  where
    envVarsFrom e = [(x, k') | (x, TInt k') <- envVars e]
    addr x = Expr (TPtr (TInt k)) (AddrOf (Expr (TInt k) (Var x)))
    pairForArray a [n] = do
      l <- arrayElemPtr env k (a, [n])
      r <- arrayElemPtr env k (a, [n])
      pure (l, r)
    pairForArray a [n1, n2] = do
      i <- genWrappedIndex env n1
      let row = Expr (TArray (TInt k) n2) (Index (Expr (arrayTyOf k [n1, n2]) (Var a)) [n1, n2] [i])
      j1 <- genWrappedIndex env n2
      j2 <- genWrappedIndex env n2
      pure (Expr (TPtr (TInt k)) (Binary Add row j1), Expr (TPtr (TInt k)) (Binary Add row j2))
    pairForArray _ _ = error "sameBasePair: unsupported dims"

-- | A pointer expression that is guaranteed to point into (or one past the
-- end of) its object: a pointer variable, address of a scalar, decay/.offset
-- into an array with a wrapped index, a conditional/comma of such, or such
-- a pointer plus a literal 0. (Arbitrary pointer-plus-integer is *not*
-- generated: the offset's remaining room depends on runtime state.)
genPtr :: Env -> CType -> Gen Expr
genPtr env ty@(TPtr (TInt k))
  | envDepth env <= 0 = leaf
  | otherwise =
      frequency $
        filter
          ((> 0) . fst)
          [ (3, leaf)
          , (if null arrs then 0 else 2, arrayElemPtr env k =<< elements arrs)
          , (1, node <$> (Binary Add <$> leaf <*> genLiteralOfValue sub KInt 0))
          , (1, node <$> (Cond <$> anyInt <*> genPtr sub ty <*> genPtr sub ty))
          , (1, node <$> (Comma <$> anyInt <*> genPtr sub ty))
          ]
  where
    sub = deeper env
    node = Expr ty
    arrs = arraysOfKind env k
    anyInt = genKind >>= genInt (noEffects sub)
    leaf =
      elements
        ( [Expr vty (Var x) | (x, vty) <- envVars env, decay vty == ty]
            ++ [Expr ty (AddrOf (Expr (TInt k) (Var x))) | (x, TInt k') <- envVars env, k' == k]
        )
genPtr _ ty = error ("genPtr: unsupported pointer type " ++ show ty)

ptrElemKind :: CType -> IntKind
ptrElemKind (TPtr (TInt k)) = k
ptrElemKind ty = error ("ptrElemKind: not a scalar pointer: " ++ show ty)

genPtrDiff :: Env -> [CType] -> Gen Expr
genPtrDiff env ptrs = do
  ty <- elements ptrs
  let k = ptrElemKind ty
  (l, r) <- sameBasePair env k
  pure (Expr (TInt KLong) (Binary Sub l r))

genPtrTest :: Env -> [CType] -> Gen Expr
genPtrTest env ptrs = do
  pty0 <- elements ptrs
  let k = ptrElemKind pty0
      node = Expr (TInt KInt)
  oneof
    [ do
        (l, r) <- sameBasePair env k
        op <- elements [Lt, Gt, Le, Ge, Eq, Ne]
        pure (node (Binary op l r))
    , -- Equality between pointers to different objects is defined.
      do
        op <- elements [Eq, Ne]
        node <$> (Binary op <$> genPtr env (TPtr (TInt k)) <*> genPtr env (TPtr (TInt k)))
    , node . Unary LogNot <$> genPtr env (TPtr (TInt k))
    , node <$> (Binary <$> elements [LogAnd, LogOr] <*> genPtr env (TPtr (TInt k)) <*> (genKind >>= genInt env))
    ]

-- | An operand for @sizeof@: @sizeof@ applied to a bit-field is a
-- constraint violation (gcc/clang reject it), so a bare bit-field member
-- is re-rolled. Bit-fields under a cast, comma or operator are rvalues
-- and are fine (probed against gcc).
genSizeofOperand :: Env -> IntKind -> Gen Expr
genSizeofOperand env k = do
  e <- genInt env k
  if isBareBitField e then genSizeofOperand env k else pure e
  where
    isBareBitField (Expr _ (Member base f)) = case fieldTypeOf (pointeeOf (decay (exprType base))) f of
      Just (TBitField _ _) -> True
      _ -> False
    isBareBitField _ = False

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
